mod alist_path;
mod assets;
pub mod auth;
mod browse_cache;
mod http;
mod lock;
pub(crate) mod netmask;
mod router;
mod schema;
mod server;
mod store;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub use auth::AuthConfig;
use chrono::{DateTime, Local, Utc};
use chrono_tz::Tz;
pub use server::WebHandle;
pub use store::{ApplyError, ConfigStore, Persist, Snapshot, Store, WebStore};
use tokio::sync::{mpsc, oneshot};
use tokio_cron_scheduler::JobScheduler;
use tracing::{error, info, warn};

use crate::{
    config::{Config, ValidationIssue},
    mediawarp::Supervisor,
    plugin::{self, PluginsConfig},
    schedule,
    web_config::WebConfig,
};

const WATCH_INTERVAL: Duration = Duration::from_secs(2);

pub(crate) const APPLY_TIMEOUT: Duration = Duration::from_secs(45);

/// 面板一次最多并发触发的任务数；`/api/run-all` 会排队而不是把线程池打满。
const MAX_PANEL_TASKS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadSource {
    Panel,
    File,
    Manual,
}

impl ReloadSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::File => "file",
            Self::Manual => "manual",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Panel => "管理面板保存",
            Self::File => "配置文件变更",
            Self::Manual => "手工重新加载",
        }
    }
}

#[derive(Debug)]
pub enum ApplyOutcome {
    Applied(ApplyReport),
    Rejected(Vec<ValidationIssue>),
    Locked(Vec<String>),
    /// 提交的 `base_version` 已经过期：别的会话或外部文件先改了一步。
    Conflict {
        scope: &'static str,
        version: u64,
    },
    Failed(String),
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ApplyReport {
    pub version: u64,
    pub scheduled_count: usize,
    pub duration_ms: u64,
    pub source: String,
    pub scope: &'static str,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
    pub locked_tasks: Vec<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RuntimeStatus {
    pub scheduled_count: usize,
    pub reload_count: u64,
    pub last_reload_at: Option<String>,
    pub last_reload_source: Option<String>,
    pub last_error: Option<String>,
}

pub struct AdminContext {
    pub store: Arc<ConfigStore>,
    pub web_store: Arc<WebStore>,
    /// 插件配置（plugins.yaml），与业务配置、面板配置互相独立。
    pub plugins: Arc<Store<PluginsConfig>>,
    /// 插件运行状态：同一时间只允许一个插件任务，报告保留最近一次。
    pub plugin_runtime: Arc<Mutex<plugin::RuntimeState>>,
    pub web: Mutex<Option<WebHandle>>,
    pub mediawarp: Arc<Supervisor>,
    pub guard: auth::LoginGuard,
    pub sessions: auth::SessionStore,
    /// 认证配置按版本缓存，避免每个请求都克隆整份 `WebConfig` 并重解析 CIDR。
    auth_cache: RwLock<Arc<AuthConfig>>,
    /// `/api/state` 的脱敏序列化结果，按版本命中。
    state_cache: Mutex<Option<StateSnapshot>>,
    /// `/api/runtime` 的 next_runs 缓存：cron 解析只在任务变化或上次结果过期时重做。
    next_runs_cache: Mutex<NextRunsCache>,
    pub schema_json: Arc<str>,
    pub commands: mpsc::Sender<AdminCommand>,
    pub status: Mutex<RuntimeStatus>,
    pub runners: Mutex<schedule::RunRegistry>,
    pub alist_clients: Mutex<std::collections::HashMap<String, (Arc<alist::Client>, String)>>,
    pub browse_cache: Arc<browse_cache::BrowseCache>,
    /// 面板触发任务的全局闸门（信号量），避免一次「运行所有」把运行时压垮。
    pub task_slots: Arc<tokio::sync::Semaphore>,
    pub tz: chrono_tz::Tz,
    pub handle: tokio::runtime::Handle,
    pub config_path: PathBuf,
    pub web_config_path: PathBuf,
    pub timezone: String,
    pub started_at: String,
}

/// `/api/state` 的可缓存部分：版本号与对应的脱敏 JSON。
#[derive(Clone)]
pub struct StateSnapshot {
    pub version: u64,
    pub web_version: u64,
    pub config_json: Arc<str>,
    pub web_json: Arc<str>,
}

/// `/api/runtime` 的 next_runs 缓存。
///
/// 面板每 3 秒轮询一次，而 `CronParser::parse` + `find_next_occurrence` 是纯 CPU 工作：
/// 任务数一多，这部分就会占满每次轮询。缓存按「配置版本 + cron 文本 + 是否过期」失效，
/// 因此任务不变时轮询只剩一次哈希查找。
#[derive(Default)]
struct NextRunsCache {
    /// 缓存对应的业务配置版本；版本变了整表作废。
    version: u64,
    /// key（`module:id`）→ (cron 文本, 下次运行时间)。
    entries: HashMap<String, (String, DateTime<Tz>)>,
}

impl AdminContext {
    pub fn web_config(&self) -> WebConfig {
        self.web_store.snapshot().config
    }

    pub fn auth(&self) -> Arc<AuthConfig> {
        self.auth_cache
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// 面板配置热更新后重建认证缓存（凭据、可信代理或 HTTPS 声明可能都变了）。
    pub fn refresh_auth(&self) {
        let web = self.web_config();
        let trusted = web.trusted_cidrs();
        let https = web.https;
        let auth =
            Arc::new(AuthConfig::new(web.username, web.password).with_security(trusted, https));
        *self
            .auth_cache
            .write()
            .unwrap_or_else(|err| err.into_inner()) = auth;
    }

    /// 取（必要时重建）`/api/state` 里的脱敏配置 JSON。
    pub fn state_snapshot(&self) -> std::result::Result<StateSnapshot, String> {
        let business = self.store.snapshot();
        let web = self.web_store.snapshot();

        if let Ok(cache) = self.state_cache.lock()
            && let Some(entry) = cache.as_ref()
            && entry.version == business.version
            && entry.web_version == web.version
        {
            return Ok(entry.clone());
        }

        let config_json: Arc<str> = Arc::from(
            serde_json::to_string(&business.config.masked())
                .map_err(|err| format!("序列化业务配置失败: {err}"))?,
        );
        let web_json: Arc<str> = Arc::from(
            serde_json::to_string(&web.config.masked())
                .map_err(|err| format!("序列化面板配置失败: {err}"))?,
        );

        let snapshot = StateSnapshot {
            version: business.version,
            web_version: web.version,
            config_json,
            web_json,
        };
        if let Ok(mut cache) = self.state_cache.lock() {
            *cache = Some(snapshot.clone());
        }
        Ok(snapshot)
    }

    pub fn web_enabled(&self) -> bool {
        self.web
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .is_some()
    }

    /// 运行时状态中排队与执行中的任务；主配置内核和调度器共用一个事实来源。
    pub fn running_json(&self) -> serde_json::Value {
        let mut keys = schedule::running_tasks();
        keys.extend(crate::task_state::active_keys());
        keys.sort();
        keys.dedup();
        serde_json::to_value(keys).unwrap_or(serde_json::Value::Null)
    }

    pub fn status_json(&self) -> serde_json::Value {
        let status = match self.status.lock() {
            Ok(status) => status.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        serde_json::to_value(status).unwrap_or(serde_json::Value::Null)
    }

    pub fn next_runs_json(&self) -> serde_json::Value {
        // 先收集「key + 有效 cron 文本」：空 cron 与 None 在旧实现里也是解析后丢弃，
        // 提前过滤可以让缓存表只装真正需要算的任务。
        let entries: Vec<(String, String)> = self.store.with_config(|config| {
            let mut entries: Vec<(String, String)> = Vec::new();
            let mut push = |module: &str, id: &str, cron: &Option<String>| {
                let Some(cron) = cron.as_deref().map(str::trim).filter(|raw| !raw.is_empty())
                else {
                    return;
                };
                entries.push((format!("{module}:{id}"), cron.to_string()));
            };
            for task in &config.alist2strm_tasks {
                push(schedule::MODULE_ALIST2STRM, &task.id, &task.cron);
            }
            for task in &config.ani2alist_tasks {
                push(schedule::MODULE_ANI2ALIST, &task.id, &task.cron);
            }
            for task in &config.library_poster_tasks {
                push(schedule::MODULE_LIBRARY_POSTER, &task.id, &task.cron);
            }
            entries
        });

        let version = self.store.version();
        let now = Utc::now().with_timezone(&self.tz);
        let mut cache = self
            .next_runs_cache
            .lock()
            .unwrap_or_else(|err| err.into_inner());

        if cache.version != version {
            cache.entries.clear();
            cache.version = version;
        }
        // 任务被删除后不能把它的下次运行时间继续挂在响应里。
        let live: std::collections::HashSet<&str> =
            entries.iter().map(|(key, _)| key.as_str()).collect();
        cache.entries.retain(|key, _| live.contains(key.as_str()));
        drop(live);

        let mut map = serde_json::Map::new();
        for (key, cron) in entries {
            let next = match cache.entries.get(&key) {
                // cron 没改且上次算出的时间还没到，直接复用。
                Some((cached_cron, next)) if cached_cron == &cron && *next > now => Some(*next),
                _ => schedule::next_run_at(&cron, self.tz),
            };
            let Some(next) = next else {
                cache.entries.remove(&key);
                continue;
            };
            cache.entries.insert(key.clone(), (cron, next));
            map.insert(
                key,
                serde_json::Value::String(next.format("%Y-%m-%d %H:%M:%S").to_string()),
            );
        }
        serde_json::Value::Object(map)
    }

    pub fn runtime_json(&self) -> serde_json::Value {
        let mut runtime = self.status_json();
        if let serde_json::Value::Object(map) = &mut runtime {
            map.insert("next_runs".to_string(), self.next_runs_json());
            map.insert("running".to_string(), self.running_json());
            map.insert(
                "boot_id".to_string(),
                serde_json::Value::String(crate::task_state::boot_id()),
            );
            map.insert(
                "task_runs".to_string(),
                serde_json::to_value(crate::task_state::records())
                    .unwrap_or(serde_json::Value::Null),
            );
            map.insert("mediawarp".to_string(), self.mediawarp.status_json());
        }
        runtime
    }

    /// `/healthz` 的响应体：只读内存状态，不含配置路径、凭据或客户端地址。
    ///
    /// 面板首页需要登录，不适合做容器探针；这里刻意做成免认证的极简端点。
    /// MediaWarp 处于 failed/starting 只作为信息返回，不影响 HTTP 200——
    /// 否则代理起不来会让编排层不断重启整个容器。
    pub fn health_json(&self) -> serde_json::Value {
        let status = match self.status.lock() {
            Ok(status) => status.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        let mediawarp = self.mediawarp.status_json();
        serde_json::json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
            "scheduled_count": status.scheduled_count,
            "started_at": self.started_at,
            "mediawarp_phase": mediawarp.get("phase").cloned().unwrap_or(serde_json::Value::Null),
        })
    }
}

// 控制命令只在配置变更 / 重启时才发一条，队列深度以个位数计；把大 variant 装箱
// 只会给所有构造点与匹配点增加解引用噪音，收益不抵成本。
#[allow(clippy::large_enum_variant)]
pub enum AdminCommand {
    Apply {
        config: Config,
        source: ReloadSource,
        /// 面板提交时携带的乐观锁版本；文件/手工重载为 `None`（直接采纳磁盘内容）。
        expected_version: Option<u64>,
        reply: std_mpsc::SyncSender<ApplyOutcome>,
    },
    ApplyWeb {
        web: WebConfig,
        source: ReloadSource,
        expected_version: Option<u64>,
        reply: std_mpsc::SyncSender<ApplyOutcome>,
    },
    MediaWarpRestart {
        reply: std_mpsc::SyncSender<Result<String, String>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

pub struct Runtime {
    pub ctx: Arc<AdminContext>,
    watcher: Option<WatcherHandle>,
    supervisor: Option<tokio::task::JoinHandle<()>>,
    scheduler_gate: Arc<crate::dispatch::DispatchGate>,
}

impl Runtime {
    pub async fn start(
        config_path: PathBuf,
        config: Config,
        web_config_path: PathBuf,
        web_config: WebConfig,
        tz: chrono_tz::Tz,
    ) -> Result<(Self, usize), String> {
        let scheduled = schedule::create_scheduler(config.clone(), tz)
            .await
            .map_err(|err| format!("初始化调度器失败: {err}"))?;
        let (mut scheduler, scheduled_count) = (scheduled.scheduler, scheduled.scheduled_count);
        let scheduler_gate = scheduled.gate.clone();
        scheduler_gate.open();
        let (runners, alist_clients) = (scheduled.runners, scheduled.alist_clients);
        scheduler
            .start()
            .await
            .map_err(|err| format!("启动调度器失败: {err}"))?;

        let store = Arc::new(ConfigStore::new(config_path.clone(), config));
        let web_store = Arc::new(WebStore::new(web_config_path.clone(), web_config.clone()));

        let plugins_path = plugin::default_path(&config_path);
        let plugins_config = match PluginsConfig::load(&plugins_path) {
            Ok(config) => config,
            Err(err) => {
                warn!(
                    path = %plugins_path.display(),
                    error = %err,
                    "插件配置读取失败，将使用内置默认值"
                );
                PluginsConfig::default()
            }
        };
        let plugins = Arc::new(Store::new(plugins_path, plugins_config));

        let (command_tx, command_rx) = mpsc::channel::<AdminCommand>(16);

        let mediawarp_base = config_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."))
            .to_path_buf();
        let mediawarp = Supervisor::new(mediawarp_base);

        let sessions = auth::SessionStore::load(
            Some(auth::SessionStore::path_for(web_config_path.as_path())),
            &auth::AuthConfig::new(web_config.username.clone(), web_config.password.clone()),
        );

        let auth_cache = Arc::new(
            auth::AuthConfig::new(web_config.username.clone(), web_config.password.clone())
                .with_security(web_config.trusted_cidrs(), web_config.https),
        );

        let ctx = Arc::new(AdminContext {
            store,
            web_store,
            plugins,
            plugin_runtime: Arc::new(Mutex::new(plugin::RuntimeState::default())),
            web: Mutex::new(None),
            mediawarp: mediawarp.clone(),
            guard: auth::LoginGuard::default(),
            sessions,
            auth_cache: RwLock::new(auth_cache),
            state_cache: Mutex::new(None),
            next_runs_cache: Mutex::new(NextRunsCache::default()),
            schema_json: schema::schema_json(),
            commands: command_tx,
            status: Mutex::new(RuntimeStatus {
                scheduled_count,
                ..RuntimeStatus::default()
            }),
            runners: Mutex::new(runners),
            alist_clients: Mutex::new(alist_clients),
            browse_cache: Arc::new(browse_cache::BrowseCache::new()),
            task_slots: Arc::new(tokio::sync::Semaphore::new(MAX_PANEL_TASKS)),
            tz,
            handle: tokio::runtime::Handle::current(),
            config_path,
            web_config_path,
            timezone: tz.to_string(),
            started_at: now_rfc3339(),
        });

        if web_config.enable {
            match server::start(ctx.clone()) {
                Ok(handle) => {
                    info!(
                        listen = %web_config.listen,
                        auth = !web_config.password.is_empty(),
                        "Web 管理面板已启动"
                    );
                    *ctx.web.lock().unwrap_or_else(|err| err.into_inner()) = Some(handle);
                }
                Err(err) => {
                    let _ = scheduler.shutdown().await;
                    return Err(err);
                }
            }
        } else {
            info!("Web 管理面板未启用（web.enable = false）");
        }

        let initial_mediawarp = ctx.store.snapshot().config.mediawarp;
        match mediawarp.bootstrap(&initial_mediawarp).await {
            Ok(report) if report.changed => info!(note = %report.note, "MediaWarp 托管已初始化"),
            Ok(_) => info!("MediaWarp 配置未变化，跳过初始化重启"),
            Err(err) => warn!(error = %err, "MediaWarp 初始化失败，可在面板修正后保存重试"),
        }

        let supervisor = tokio::spawn(supervise(
            ctx.clone(),
            command_rx,
            Some(scheduler),
            Some(scheduler_gate.clone()),
            tz,
        ));

        let watcher_ctx = ctx.clone();
        let runtime = Self {
            ctx,
            watcher: Some(spawn_watcher(watcher_ctx)),
            supervisor: Some(supervisor),
            scheduler_gate,
        };

        Ok((runtime, scheduled_count))
    }

    pub fn web_enabled(&self) -> bool {
        self.ctx.web_enabled()
    }

    pub fn mediawarp_enabled(&self) -> bool {
        self.ctx.mediawarp.managed()
    }

    pub async fn shutdown(&mut self) {
        self.scheduler_gate.close();
        if let Some(mut watcher) = self.watcher.take() {
            watcher.stop();
        }
        let web = self
            .ctx
            .web
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        if let Some(mut handle) = web {
            handle.stop();
        }
        self.ctx.mediawarp.shutdown().await;

        let (reply, receiver) = oneshot::channel();
        if self
            .ctx
            .commands
            .send(AdminCommand::Shutdown { reply })
            .await
            .is_ok()
        {
            let _ = receiver.await;
        }
        if let Some(handle) = self.supervisor.take() {
            let _ = handle.await;
        }
    }
}

async fn supervise(
    ctx: Arc<AdminContext>,
    mut commands: mpsc::Receiver<AdminCommand>,
    mut current: Option<JobScheduler>,
    mut current_gate: Option<Arc<crate::dispatch::DispatchGate>>,
    tz: chrono_tz::Tz,
) {
    while let Some(command) = commands.recv().await {
        match command {
            AdminCommand::Apply {
                config,
                source,
                expected_version,
                reply,
            } => {
                let outcome = apply_with_gate(
                    &ctx,
                    &mut current,
                    &mut current_gate,
                    tz,
                    config,
                    source,
                    expected_version,
                )
                .await;
                let _ = reply.send(outcome);
            }
            AdminCommand::ApplyWeb {
                web,
                source,
                expected_version,
                reply,
            } => {
                let outcome = apply_web(&ctx, web, source, expected_version).await;
                let _ = reply.send(outcome);
            }
            AdminCommand::MediaWarpRestart { reply } => {
                let config = ctx.store.snapshot().config.mediawarp;
                let outcome = ctx.mediawarp.restart_now(&config).await;
                let _ = reply.send(outcome.map(|report| report.note));
            }
            AdminCommand::Shutdown { reply } => {
                if let Some(gate) = current_gate.take() {
                    gate.close();
                }
                if let Some(mut scheduler) = current.take()
                    && let Err(err) = scheduler.shutdown().await
                {
                    warn!(error = %err, "关闭调度器失败");
                }
                let _ = reply.send(());
                return;
            }
        }
    }

    if let Some(gate) = current_gate.take() {
        gate.close();
    }
    if let Some(mut scheduler) = current.take() {
        let _ = scheduler.shutdown().await;
    }
}

#[cfg(test)]
async fn apply(
    ctx: &Arc<AdminContext>,
    current: &mut Option<JobScheduler>,
    tz: chrono_tz::Tz,
    config: Config,
    source: ReloadSource,
    expected_version: Option<u64>,
) -> ApplyOutcome {
    let mut gate = None;
    apply_with_gate(
        ctx,
        current,
        &mut gate,
        tz,
        config,
        source,
        expected_version,
    )
    .await
}

async fn apply_with_gate(
    ctx: &Arc<AdminContext>,
    current: &mut Option<JobScheduler>,
    current_gate: &mut Option<Arc<crate::dispatch::DispatchGate>>,
    tz: chrono_tz::Tz,
    config: Config,
    source: ReloadSource,
    expected_version: Option<u64>,
) -> ApplyOutcome {
    let started = Instant::now();

    // 面板路径必须带版本基线：缺了直接拒绝，绝不能退化成「无校验地覆盖」。
    if source == ReloadSource::Panel && expected_version.is_none() {
        let message = "面板保存缺少 base_version".to_string();
        record_failure(ctx, message.clone(), source);
        return ApplyOutcome::Failed(message);
    }

    let running = schedule::active_tasks();
    let current_value = serde_json::to_value(&ctx.store.snapshot().config);
    let next_value = serde_json::to_value(&config);
    let locked_tasks = Vec::new();
    let config = if running.is_empty() {
        config
    } else {
        match (current_value, next_value) {
            (Ok(current), Ok(next)) => {
                let changed = lock::changed_locked(&current, &next, &running);
                if !changed.is_empty() {
                    warn!(tasks = ?changed, "提交改动了活动任务的配置，已拒绝或等待重试");
                    return ApplyOutcome::Locked(changed);
                }
                config
            }
            _ => {
                warn!("配置序列化失败，本次跳过运行中任务保护");
                config
            }
        }
    };

    let issues = config.validate();
    if !issues.is_empty() {
        let message = format!("配置校验未通过（{} 处问题）", issues.len());
        record_failure(ctx, message, source);
        return ApplyOutcome::Rejected(issues);
    }

    // 先暂停旧调度器派发：事务失败时不会留下新任务已生成/删除文件的副作用。
    // 旧调度器门禁由 pause 负责在失败时自动恢复；只有成功时才由新门禁替换。
    let pause = current_gate.take().map(crate::dispatch::GatePause::new);

    let scheduled = match schedule::create_scheduler(config.clone(), tz).await {
        Ok(result) => result,
        Err(err) => {
            if let Some(pause) = pause {
                *current_gate = Some(pause.into_gate());
            }
            let message = format!("构建调度任务失败: {err}");
            record_failure(ctx, message.clone(), source);
            return ApplyOutcome::Failed(message);
        }
    };
    let (mut scheduler, scheduled_count) = (scheduled.scheduler, scheduled.scheduled_count);
    let (runners_next, alist_clients_next) = (scheduled.runners, scheduled.alist_clients);
    let new_gate = scheduled.gate.clone();

    if let Err(err) = scheduler.start().await {
        let _ = scheduler.shutdown().await;
        if let Some(pause) = pause {
            *current_gate = Some(pause.into_gate());
        }
        let message = format!("启动新调度器失败: {err}");
        record_failure(ctx, message.clone(), source);
        return ApplyOutcome::Failed(message);
    }

    let previous_config = ctx.store.snapshot().config;
    let panel_save = source == ReloadSource::Panel;
    // 面板保存先走 CAS 写盘，再做 MediaWarp 提交；文件监听来源已在磁盘上，直接采纳。
    let version = match (source, expected_version) {
        (ReloadSource::Panel, Some(expected)) => {
            let store = Arc::clone(&ctx.store);
            let pending = config.clone();
            let applied =
                tokio::task::spawn_blocking(move || store.apply_if_version(pending, expected))
                    .await
                    .unwrap_or_else(|err| {
                        Err(ApplyError::Write(format!("配置写盘任务失败: {err}")))
                    });
            match applied {
                Ok(version) => version,
                Err(ApplyError::Conflict(current)) => {
                    let _ = scheduler.shutdown().await;
                    if let Some(pause) = pause {
                        *current_gate = Some(pause.into_gate());
                    }
                    return ApplyOutcome::Conflict {
                        scope: "business",
                        version: current,
                    };
                }
                Err(ApplyError::Write(err)) => {
                    let message = format!("写入业务配置文件失败: {err}");
                    let _ = scheduler.shutdown().await;
                    if let Some(pause) = pause {
                        *current_gate = Some(pause.into_gate());
                    }
                    record_failure(ctx, message.clone(), source);
                    return ApplyOutcome::Failed(message);
                }
            }
        }
        (ReloadSource::Panel, None) => {
            let _ = scheduler.shutdown().await;
            if let Some(pause) = pause {
                *current_gate = Some(pause.into_gate());
            }
            record_failure(ctx, "面板保存缺少 base_version".to_string(), source);
            return ApplyOutcome::Failed("面板保存缺少 base_version".to_string());
        }
        _ => ctx.store.adopt(config.clone()),
    };

    // MediaWarp 是最后的外部副作用。失败时面板路径补偿恢复业务文件；
    // 只有磁盘与版本仍等于本次写入才恢复，不覆盖并发的外部编辑。
    let mut mediawarp_note: Option<String> = None;
    match ctx.mediawarp.commit(&config.mediawarp).await {
        Ok(report) => {
            ctx.mediawarp.finish().await;
            if report.changed {
                mediawarp_note = Some(report.note);
            }
        }
        Err(message) => {
            let _ = scheduler.shutdown().await;
            ctx.mediawarp.undo().await;
            if panel_save {
                let store = Arc::clone(&ctx.store);
                let written = config.clone();
                let previous = previous_config.clone();
                let restored = tokio::task::spawn_blocking(move || {
                    store.rollback_if_unchanged(version, &written, &previous)
                })
                .await
                .unwrap_or(false);
                if !restored {
                    warn!("业务配置未能安全补偿恢复（可能已有外部修改），将保留磁盘内容等待重载");
                }
            } else {
                let store = Arc::clone(&ctx.store);
                let written = config.clone();
                let previous = previous_config.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    store.restore_memory_if_unchanged(version, &written, &previous)
                })
                .await;
            }
            if let Some(pause) = pause {
                *current_gate = Some(pause.into_gate());
            }
            record_failure(ctx, message.clone(), source);
            return ApplyOutcome::Failed(message);
        }
    }

    if let Some(mut previous_scheduler) = current.replace(scheduler)
        && let Err(err) = previous_scheduler.shutdown().await
    {
        warn!(error = %err, "关闭旧调度器时出错");
    }
    {
        let mut registry = ctx.runners.lock().unwrap_or_else(|err| err.into_inner());
        *registry = runners_next;
        let keys = registry.keys();
        crate::task_state::prune(&keys);
    }
    {
        let mut clients = ctx
            .alist_clients
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        for alist_id in clients.keys() {
            ctx.browse_cache.invalidate_alist(alist_id);
        }
        *clients = alist_clients_next;
    }
    if let Some(pause) = pause {
        pause.commit();
    }
    *current_gate = Some(new_gate.clone());
    new_gate.open();

    let warnings = if locked_tasks.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "任务 {} 正在运行，本次提交未应用；请等任务结束后再保存",
            locked_tasks.join("、")
        )]
    };
    let notes = mediawarp_note.into_iter().collect::<Vec<_>>();
    let report = ApplyReport {
        version,
        scheduled_count,
        duration_ms: started.elapsed().as_millis() as u64,
        source: source.as_str().to_string(),
        scope: "business",
        warnings,
        notes,
        locked_tasks,
    };

    {
        let mut status = ctx.status.lock().unwrap_or_else(|err| err.into_inner());
        status.scheduled_count = scheduled_count;
        status.reload_count += 1;
        status.last_reload_at = Some(now_rfc3339());
        status.last_reload_source = Some(source.label().to_string());
        status.last_error = None;
    }

    info!(
        version,
        scheduled_count,
        source = source.as_str(),
        duration_ms = report.duration_ms,
        "业务配置已热重载"
    );

    ApplyOutcome::Applied(report)
}

enum ServicePlan {
    Keep,
    Stop,
    Switch {
        listener: std::net::TcpListener,
        listen: String,
    },
}

/// 面板配置保存失败的两类原因：版本冲突要回 409，其余按 500 处理。
enum SaveFailure {
    Conflict(u64),
    Message(String),
}

async fn apply_web(
    ctx: &Arc<AdminContext>,
    web: WebConfig,
    source: ReloadSource,
    expected_version: Option<u64>,
) -> ApplyOutcome {
    let started = Instant::now();

    if source == ReloadSource::Panel && expected_version.is_none() {
        let message = "面板保存缺少 base_version".to_string();
        record_failure(ctx, message.clone(), source);
        return ApplyOutcome::Failed(message);
    }

    let issues = web.validate();
    if !issues.is_empty() {
        let message = format!("面板配置校验未通过（{} 处问题）", issues.len());
        record_failure(ctx, message, source);
        return ApplyOutcome::Rejected(issues);
    }

    let previous = ctx.web_config();
    let notes = previous.realtime_notes(&web);

    let plan = if web.enable {
        let current = ctx
            .web
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map(|handle| handle.listen.clone());
        if current.as_deref() == Some(web.listen.as_str()) {
            ServicePlan::Keep
        } else {
            match server::bind(&web.listen, !web.password.is_empty()) {
                Ok(listener) => ServicePlan::Switch {
                    listener,
                    listen: web.listen.clone(),
                },
                Err(err) => {
                    let message = format!("切换面板监听失败: {err}");
                    record_failure(ctx, message.clone(), source);
                    return ApplyOutcome::Failed(message);
                }
            }
        }
    } else if ctx.web_enabled() {
        ServicePlan::Stop
    } else {
        ServicePlan::Keep
    };

    // 写盘和版本比较通过前不切换现有监听；冲突或写失败时继续服务旧配置。
    let saved = match (source, expected_version) {
        (ReloadSource::Panel, Some(expected)) => {
            let store = Arc::clone(&ctx.web_store);
            let pending = web.clone();
            let applied =
                tokio::task::spawn_blocking(move || store.apply_if_version(pending, expected))
                    .await
                    .unwrap_or_else(|err| {
                        Err(ApplyError::Write(format!("配置写盘任务失败: {err}")))
                    });
            match applied {
                Ok(version) => Ok(version),
                Err(ApplyError::Conflict(current)) => Err(SaveFailure::Conflict(current)),
                Err(ApplyError::Write(err)) => {
                    Err(SaveFailure::Message(format!("写入面板配置文件失败: {err}")))
                }
            }
        }
        (ReloadSource::Panel, None) => Err(SaveFailure::Message("缺少 base_version".to_string())),
        _ => Ok(ctx.web_store.adopt(web.clone())),
    };
    let version = match saved {
        Ok(version) => version,
        Err(failure) => {
            return match failure {
                SaveFailure::Conflict(version) => {
                    warn!(
                        expected = expected_version,
                        version, "面板配置版本已变化，本次保存被拒绝"
                    );
                    ApplyOutcome::Conflict {
                        scope: "web",
                        version,
                    }
                }
                SaveFailure::Message(message) => {
                    record_failure(ctx, message.clone(), source);
                    ApplyOutcome::Failed(message)
                }
            };
        }
    };

    let previous_handle = {
        let mut slot = ctx.web.lock().unwrap_or_else(|err| err.into_inner());
        match plan {
            ServicePlan::Keep => None,
            ServicePlan::Stop => slot.take(),
            ServicePlan::Switch { listener, listen } => {
                match server::serve(ctx.clone(), listener, listen.clone()) {
                    Ok(handle) => {
                        let old = slot.replace(handle);
                        info!(listen = %listen, "Web 管理面板监听地址已热切换");
                        old
                    }
                    Err(err) => {
                        drop(slot);
                        let store = Arc::clone(&ctx.web_store);
                        let written = web.clone();
                        let old = previous.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            if source == ReloadSource::Panel {
                                store.rollback_if_unchanged(version, &written, &old)
                            } else {
                                store.restore_memory_if_unchanged(version, &written, &old)
                            }
                        })
                        .await;
                        let message = format!("启动新的面板监听失败: {err}");
                        record_failure(ctx, message.clone(), source);
                        return ApplyOutcome::Failed(message);
                    }
                }
            }
        }
    };
    if let Some(mut handle) = previous_handle {
        handle.stop();
    }

    if previous.username != web.username || previous.password != web.password {
        ctx.sessions.reset_for_credentials(&auth::AuthConfig::new(
            web.username.clone(),
            web.password.clone(),
        ));
        info!("面板认证信息已实时更新，旧登录会话全部失效");
    }
    // 可信代理网段与 HTTPS 声明也在这份配置里，任何一项变动都要重建认证缓存，
    // 否则客户端地址解析与 Cookie 安全属性会继续用旧规则。
    ctx.refresh_auth();

    let report = ApplyReport {
        version,
        scheduled_count: ctx.status.lock().map(|s| s.scheduled_count).unwrap_or(0),
        duration_ms: started.elapsed().as_millis() as u64,
        source: source.as_str().to_string(),
        scope: "web",
        warnings: notes,
        notes: Vec::new(),
        locked_tasks: Vec::new(),
    };

    info!(
        version,
        source = source.as_str(),
        duration_ms = report.duration_ms,
        "面板配置已保存并实时生效"
    );
    for note in &report.warnings {
        info!("{note}");
    }

    ApplyOutcome::Applied(report)
}

fn record_failure(ctx: &AdminContext, message: String, source: ReloadSource) {
    error!(source = source.as_str(), error = %message, "配置热重载失败");
    let mut status = ctx.status.lock().unwrap_or_else(|err| err.into_inner());
    status.last_error = Some(message);
    status.last_reload_at = Some(now_rfc3339());
    status.last_reload_source = Some(source.label().to_string());
}

struct WatcherHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WatcherHandle {
    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take();
    }
}

fn spawn_watcher(ctx: Arc<AdminContext>) -> WatcherHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let thread = std::thread::Builder::new()
        .name("autofilm-config-watch".to_string())
        .spawn(move || watch_loop(ctx, thread_stop))
        .ok();

    WatcherHandle { stop, thread }
}

/// 一次文件变更的处理结果，决定要不要更新「已见」水位。
enum WatchResult {
    /// 已经给出确定结论（成功应用，或内容本身不合法）：更新水位，等下次文件改动再说。
    Settled,
    /// 暂时性失败（任务占用、超时、写盘失败）：保留水位，退避后重试。
    Retry,
    /// 配置内核已停止，监听线程随之退出。
    Stop,
}

const RETRY_BACKOFF: Duration = Duration::from_secs(15);

fn retry_due(slot: &mut Option<Instant>) -> bool {
    match *slot {
        Some(at) if Instant::now() < at => false,
        _ => {
            *slot = None;
            true
        }
    }
}

fn watch_loop(ctx: Arc<AdminContext>, stop: Arc<AtomicBool>) {
    info!(
        business = %ctx.config_path.display(),
        web = %ctx.web_config_path.display(),
        interval_secs = WATCH_INTERVAL.as_secs(),
        "已启动配置文件变更监听（按 web.watch_file 实时开关）"
    );

    let mut business_retry_at: Option<Instant> = None;
    let mut web_retry_at: Option<Instant> = None;

    'watch: while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(WATCH_INTERVAL);
        if stop.load(Ordering::Relaxed) {
            break;
        }

        if !ctx.web_config().watch_file {
            continue;
        }

        if ctx.store.config_changed_on_disk() && retry_due(&mut business_retry_at) {
            match reload_business_from_disk(&ctx) {
                WatchResult::Settled => ctx.store.mark_seen(),
                WatchResult::Retry => business_retry_at = Some(Instant::now() + RETRY_BACKOFF),
                WatchResult::Stop => break 'watch,
            }
        }

        if ctx.web_store.config_changed_on_disk() && retry_due(&mut web_retry_at) {
            match reload_web_from_disk(&ctx) {
                WatchResult::Settled => ctx.web_store.mark_seen(),
                WatchResult::Retry => web_retry_at = Some(Instant::now() + RETRY_BACKOFF),
                WatchResult::Stop => break 'watch,
            }
        }
    }
}

/// 读磁盘上的 `config.yaml` 并交给配置内核应用。
///
/// 只有「应用成功」与「内容本身不合法」才更新水位：前者说明磁盘与内存一致，
/// 后者重试也没用（解析/校验失败是确定性的，用户必须再改文件）。
/// 任务占用、超时、写盘失败都保留水位，退避后自动重试——否则一次临时失败就会
/// 把用户的修改永久丢掉。
fn reload_business_from_disk(ctx: &AdminContext) -> WatchResult {
    let config = match Config::load(&ctx.config_path) {
        Ok(config) => config,
        Err(err) => {
            warn!(
                path = %ctx.config_path.display(),
                error = %err,
                "检测到业务配置变化，但解析失败，已保留当前运行配置"
            );
            return WatchResult::Settled;
        }
    };

    let (reply, receiver) = std_mpsc::sync_channel(1);
    if ctx
        .commands
        .blocking_send(AdminCommand::Apply {
            config,
            source: ReloadSource::File,
            expected_version: None,
            reply,
        })
        .is_err()
    {
        return WatchResult::Stop;
    }

    match receiver.recv_timeout(APPLY_TIMEOUT) {
        Ok(ApplyOutcome::Applied(report)) => {
            info!(
                version = report.version,
                scheduled_count = report.scheduled_count,
                "业务配置文件改动已热重载"
            );
            WatchResult::Settled
        }
        Ok(ApplyOutcome::Rejected(issues)) => {
            warn!(
                count = issues.len(),
                "业务配置文件改动未通过校验，已保留当前运行配置"
            );
            WatchResult::Settled
        }
        Ok(ApplyOutcome::Conflict { .. }) => {
            warn!("文件监听不应出现版本冲突，已按当前磁盘内容重试");
            WatchResult::Retry
        }
        Ok(ApplyOutcome::Failed(message)) => {
            warn!(error = %message, "业务配置应用失败，将在稍后重试");
            WatchResult::Retry
        }
        Ok(ApplyOutcome::Locked(tasks)) => {
            warn!(tasks = ?tasks, "业务配置改动了运行中任务，将在任务结束后重试");
            WatchResult::Retry
        }
        Err(std_mpsc::RecvTimeoutError::Timeout) => {
            warn!("等待业务配置热重载结果超时，将在稍后重试");
            WatchResult::Retry
        }
        Err(std_mpsc::RecvTimeoutError::Disconnected) => WatchResult::Stop,
    }
}

fn reload_web_from_disk(ctx: &AdminContext) -> WatchResult {
    let web = match WebConfig::load(&ctx.web_config_path) {
        Ok(web) => web,
        Err(err) => {
            warn!(
                path = %ctx.web_config_path.display(),
                error = %err,
                "检测到面板配置变化，但解析失败，已保留当前运行配置"
            );
            return WatchResult::Settled;
        }
    };

    let (reply, receiver) = std_mpsc::sync_channel(1);
    if ctx
        .commands
        .blocking_send(AdminCommand::ApplyWeb {
            web,
            source: ReloadSource::File,
            expected_version: None,
            reply,
        })
        .is_err()
    {
        return WatchResult::Stop;
    }

    match receiver.recv_timeout(APPLY_TIMEOUT) {
        Ok(ApplyOutcome::Applied(_)) => {
            info!(
                path = %ctx.web_config_path.display(),
                "面板配置文件改动已载入并实时生效"
            );
            WatchResult::Settled
        }
        Ok(ApplyOutcome::Rejected(issues)) => {
            warn!(
                count = issues.len(),
                "面板配置文件改动未通过校验，已保留当前运行配置"
            );
            WatchResult::Settled
        }
        Ok(ApplyOutcome::Conflict { .. }) => {
            warn!("文件监听不应出现版本冲突，已按当前磁盘内容重试");
            WatchResult::Retry
        }
        Ok(ApplyOutcome::Failed(message)) => {
            warn!(error = %message, "面板配置保存失败，将在稍后重试");
            WatchResult::Retry
        }
        Ok(ApplyOutcome::Locked(tasks)) => {
            warn!(tasks = ?tasks, "面板配置改动被锁定，将在稍后重试");
            WatchResult::Retry
        }
        Err(std_mpsc::RecvTimeoutError::Timeout) => {
            warn!("等待面板配置保存结果超时，将在稍后重试");
            WatchResult::Retry
        }
        Err(std_mpsc::RecvTimeoutError::Disconnected) => WatchResult::Stop,
    }
}

fn now_rfc3339() -> String {
    Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;
    use crate::schedule::utils::shared_guard;

    const YAML: &str = "\
alist2strm_tasks:
  - id: 动漫
    cron: 0 0 20 * * *
    alist: a
    source_dir: /ani
    target_dir: /media/ani
  - id: 电影
    cron: 0 0 21 * * *
    alist: a
    source_dir: /movie
    target_dir: /media/movie
";

    /// 能通过校验、且不与其它用例共用任务 ID 的配置，用于版本冲突类用例。
    const CAS_YAML: &str = "\
alist:
  - id: a
    base_url: http://alist:5244
alist2strm_tasks:
  - id: 版本冲突测试
    cron: 0 0 20 * * *
    alist: a
    source_dir: /cas
    target_dir: /media/cas
";

    fn test_context(dir: &std::path::Path, config: Config) -> Arc<AdminContext> {
        let (tx, _rx) = mpsc::channel(1);
        Arc::new(AdminContext {
            store: Arc::new(ConfigStore::new(dir.join("config.yaml"), config)),
            web_store: Arc::new(WebStore::new(dir.join("web.yaml"), WebConfig::default())),
            plugins: Arc::new(Store::new(
                dir.join("plugins.yaml"),
                PluginsConfig::default(),
            )),
            plugin_runtime: Arc::new(Mutex::new(plugin::RuntimeState::default())),
            web: Mutex::new(None),
            mediawarp: Supervisor::new(dir.to_path_buf()),
            guard: auth::LoginGuard::default(),
            sessions: auth::SessionStore::new(),
            auth_cache: RwLock::new(Arc::new(auth::AuthConfig::new(
                String::new(),
                String::new(),
            ))),
            state_cache: Mutex::new(None),
            next_runs_cache: Mutex::new(NextRunsCache::default()),
            schema_json: Arc::from("{}"),
            commands: tx,
            status: Mutex::new(RuntimeStatus::default()),
            runners: Mutex::new(schedule::RunRegistry::default()),
            alist_clients: Mutex::new(HashMap::new()),
            browse_cache: Arc::new(browse_cache::BrowseCache::new()),
            task_slots: Arc::new(tokio::sync::Semaphore::new(MAX_PANEL_TASKS)),
            tz: chrono_tz::UTC,
            handle: tokio::runtime::Handle::current(),
            config_path: dir.join("config.yaml"),
            web_config_path: dir.join("web.yaml"),
            timezone: "UTC".to_string(),
            started_at: String::new(),
        })
    }

    #[tokio::test]
    async fn panel_save_is_rejected_when_a_running_task_changed() {
        let dir = std::env::temp_dir().join(format!(
            "autofilm-apply-lock-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let current = Config::from_yaml(YAML).unwrap();
        let ctx = test_context(&dir, current.clone());

        let key = format!("{}:动漫", schedule::MODULE_ALIST2STRM);
        let slot = shared_guard(&key).try_acquire().expect("占用任务执行权");

        let mut next = current.clone();
        next.alist2strm_tasks[0].source_dir = "/changed".to_string();
        let outcome = apply(
            &ctx,
            &mut None,
            chrono_tz::UTC,
            next,
            ReloadSource::Panel,
            Some(ctx.store.version()),
        )
        .await;

        match outcome {
            ApplyOutcome::Locked(tasks) => assert_eq!(tasks, vec![key]),
            other => panic!("改动运行中任务应被拒绝，实际得到: {other:?}"),
        }
        assert_eq!(ctx.store.version(), 1, "被拒绝的保存不能推进版本号");
        assert!(!dir.join("config.yaml").exists(), "被拒绝的保存不能写盘");

        drop(slot);
        let mut next = current.clone();
        next.alist2strm_tasks[0].source_dir = "/changed".to_string();
        let outcome = apply(
            &ctx,
            &mut None,
            chrono_tz::UTC,
            next,
            ReloadSource::Panel,
            Some(ctx.store.version()),
        )
        .await;
        assert!(
            !matches!(outcome, ApplyOutcome::Locked(_)),
            "任务结束后不应再被锁定: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn stale_base_version_is_reported_as_conflict() {
        let dir = std::env::temp_dir().join(format!(
            "autofilm-apply-cas-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let current = Config::from_yaml(CAS_YAML).unwrap();
        let ctx = test_context(&dir, current.clone());

        let mut next = current.clone();
        next.alist2strm_tasks[0].source_dir = "/changed".to_string();
        let outcome = apply(
            &ctx,
            &mut None,
            chrono_tz::UTC,
            next,
            ReloadSource::Panel,
            Some(0),
        )
        .await;

        match outcome {
            ApplyOutcome::Conflict { scope, version } => {
                assert_eq!(scope, "business");
                assert_eq!(version, 1, "冲突时应回报当前真实版本");
            }
            other => panic!("过期版本必须被拒绝，实际得到: {other:?}"),
        }
        assert_eq!(ctx.store.version(), 1, "被拒绝的保存不能推进版本号");
        assert!(!dir.join("config.yaml").exists(), "被拒绝的保存不能写盘");
    }

    #[tokio::test]
    async fn panel_save_without_base_version_fails_closed() {
        let dir = std::env::temp_dir().join(format!(
            "autofilm-apply-nover-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let current = Config::from_yaml(CAS_YAML).unwrap();
        let ctx = test_context(&dir, current.clone());

        let outcome = apply(
            &ctx,
            &mut None,
            chrono_tz::UTC,
            current,
            ReloadSource::Panel,
            None,
        )
        .await;
        assert!(
            matches!(outcome, ApplyOutcome::Failed(_)),
            "缺少 base_version 时不得直接采纳: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn next_runs_cache_reuses_then_recomputes_on_expiry_and_version_bump() {
        let dir = std::env::temp_dir().join(format!(
            "autofilm-next-runs-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ctx = test_context(&dir, Config::from_yaml(YAML).unwrap());

        let first = ctx.next_runs_json();
        assert_eq!(
            first.as_object().map(serde_json::Map::len),
            Some(2),
            "两个任务都应算出下次运行时间: {first}"
        );
        {
            let cache = ctx.next_runs_cache.lock().unwrap();
            assert_eq!(cache.version, ctx.store.version());
            assert_eq!(cache.entries.len(), 2, "命中后应缓存全部任务");
        }

        // 配置没变：直接复用缓存，返回值与首次一致。
        assert_eq!(ctx.next_runs_json(), first);

        // 把缓存时间改成过去，模拟「上次算出的时间已过」：必须重算成未来时间。
        {
            let mut cache = ctx.next_runs_cache.lock().unwrap();
            let past = Utc::now().with_timezone(&Tz::UTC) - chrono::Duration::seconds(1);
            for (_, next) in cache.entries.values_mut() {
                *next = past;
            }
        }
        assert_eq!(ctx.next_runs_json(), first, "同一条 cron 重算结果应一致");
        {
            let cache = ctx.next_runs_cache.lock().unwrap();
            let now = Utc::now().with_timezone(&Tz::UTC);
            assert!(
                cache.entries.values().all(|(_, next)| *next > now),
                "过期项必须被重算成未来时间"
            );
        }

        // 配置版本推进（哪怕内容相同）也要作废整表，避免拿旧任务的缓存。
        ctx.store.adopt(Config::from_yaml(YAML).unwrap());
        let version = ctx.store.version();
        assert_eq!(ctx.next_runs_json(), first);
        let cache = ctx.next_runs_cache.lock().unwrap();
        assert_eq!(cache.version, version, "缓存应记录新版本");
        assert_eq!(cache.entries.len(), 2);
    }

    #[tokio::test]
    async fn next_runs_cache_drops_tasks_removed_from_config() {
        let dir = std::env::temp_dir().join(format!(
            "autofilm-next-runs-prune-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ctx = test_context(&dir, Config::from_yaml(YAML).unwrap());
        assert_eq!(
            ctx.next_runs_json().as_object().map(serde_json::Map::len),
            Some(2)
        );

        let mut trimmed = Config::from_yaml(YAML).unwrap();
        trimmed.alist2strm_tasks.truncate(1);
        ctx.store.adopt(trimmed);

        let after = ctx.next_runs_json();
        assert_eq!(after.as_object().map(serde_json::Map::len), Some(1));
        let cache = ctx.next_runs_cache.lock().unwrap();
        assert_eq!(cache.entries.len(), 1, "已删除的任务不能残留在缓存里");
    }

    #[tokio::test]
    async fn state_payload_omits_runtime_and_carries_version_etag() {
        let dir = std::env::temp_dir().join(format!(
            "autofilm-state-payload-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ctx = test_context(&dir, Config::from_yaml(YAML).unwrap());

        let response = crate::admin::router::config::state_handler(&ctx);
        let body = String::from_utf8(response.body.clone()).expect("payload 应是 UTF-8");
        assert!(
            !body.contains("\"runtime\":"),
            "首屏 payload 不应再带 runtime: {body}"
        );
        assert!(body.contains("\"schema\":"), "schema 必须保留: {body}");

        let etag = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
            .map(|(_, value)| value.clone())
            .expect("应带 ETag");
        assert_eq!(
            etag,
            format!("\"v{}-{}\"", ctx.store.version(), ctx.web_store.version()),
            "ETag 应由两份配置版本组成"
        );
        assert!(
            response
                .headers
                .iter()
                .any(|(name, value)| name.eq_ignore_ascii_case("cache-control")
                    && value.contains("no-cache")),
            "必须允许缓存但每次回源校验，否则条件请求不会发生"
        );
    }
}
