
mod assets;
pub mod auth;
mod http;
mod lock;
mod router;
mod schema;
mod server;
mod store;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub use auth::AuthConfig;
use chrono::Local;
pub use server::WebHandle;
pub use store::{ConfigStore, Persist, Snapshot, Store, WebStore};
use tokio::sync::{mpsc, oneshot};
use tokio_cron_scheduler::JobScheduler;
use tracing::{error, info, warn};

use crate::{
    config::{Config, ValidationIssue},
    mediawarp::Supervisor,
    schedule,
    web_config::WebConfig,
};

const WATCH_INTERVAL: Duration = Duration::from_secs(2);

pub(crate) const APPLY_TIMEOUT: Duration = Duration::from_secs(45);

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
    pub web: Mutex<Option<WebHandle>>,
    pub mediawarp: Arc<Supervisor>,
    pub guard: auth::LoginGuard,
    pub sessions: auth::SessionStore,
    pub schema: serde_json::Value,
    pub commands: mpsc::Sender<AdminCommand>,
    pub status: Mutex<RuntimeStatus>,
    pub runners: Mutex<schedule::RunRegistry>,
    pub alist_clients: Mutex<std::collections::HashMap<String, (Arc<alist::Client>, String)>>,
    pub tz: chrono_tz::Tz,
    pub handle: tokio::runtime::Handle,
    pub config_path: PathBuf,
    pub web_config_path: PathBuf,
    pub timezone: String,
    pub started_at: String,
}

impl AdminContext {
    pub fn web_config(&self) -> WebConfig {
        self.web_store.snapshot().config
    }

    pub fn auth(&self) -> AuthConfig {
        let web = self.web_config();
        AuthConfig::new(web.username, web.password)
    }

    pub fn web_enabled(&self) -> bool {
        self.web
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .is_some()
    }

    pub fn status_json(&self) -> serde_json::Value {
        let status = match self.status.lock() {
            Ok(status) => status.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        serde_json::to_value(status).unwrap_or(serde_json::Value::Null)
    }

    pub fn next_runs_json(&self) -> serde_json::Value {
        let entries = self.store.with_config(|config| {
            let mut entries: Vec<(String, Option<String>)> = Vec::new();
            for task in &config.alist2strm_tasks {
                entries.push((
                    format!("{}:{}", schedule::MODULE_ALIST2STRM, task.id),
                    task.cron.clone(),
                ));
            }
            for task in &config.ani2alist_tasks {
                entries.push((
                    format!("{}:{}", schedule::MODULE_ANI2ALIST, task.id),
                    task.cron.clone(),
                ));
            }
            for task in &config.library_poster_tasks {
                entries.push((
                    format!("{}:{}", schedule::MODULE_LIBRARY_POSTER, task.id),
                    task.cron.clone(),
                ));
            }
            entries
        });

        let mut map = serde_json::Map::new();
        for (key, cron) in entries {
            let Some(cron) = cron else { continue };
            let Some(next) = schedule::next_run_at(&cron, self.tz) else {
                continue;
            };
            map.insert(
                key,
                serde_json::Value::String(next.format("%Y-%m-%d %H:%M:%S").to_string()),
            );
        }
        serde_json::Value::Object(map)
    }

    pub fn running_json(&self) -> serde_json::Value {
        serde_json::to_value(schedule::running_tasks()).unwrap_or(serde_json::Value::Null)
    }

    pub fn runtime_json(&self) -> serde_json::Value {
        let mut runtime = self.status_json();
        if let serde_json::Value::Object(map) = &mut runtime {
            map.insert("next_runs".to_string(), self.next_runs_json());
            map.insert("running".to_string(), self.running_json());
            map.insert("mediawarp".to_string(), self.mediawarp.status_json());
        }
        runtime
    }
}

pub enum AdminCommand {
    Apply {
        config: Config,
        source: ReloadSource,
        reply: std_mpsc::SyncSender<ApplyOutcome>,
    },
    ApplyWeb {
        web: WebConfig,
        source: ReloadSource,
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
        let (runners, alist_clients) = (scheduled.runners, scheduled.alist_clients);
        scheduler
            .start()
            .await
            .map_err(|err| format!("启动调度器失败: {err}"))?;

        let store = Arc::new(ConfigStore::new(config_path.clone(), config));
        let web_store = Arc::new(WebStore::new(web_config_path.clone(), web_config.clone()));
        let (command_tx, command_rx) = mpsc::channel::<AdminCommand>(16);

        let mediawarp_base = config_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."))
            .to_path_buf();
        let mediawarp = Arc::new(Supervisor::new(mediawarp_base));

        let sessions = auth::SessionStore::load(
            Some(auth::SessionStore::path_for(web_config_path.as_path())),
            &auth::AuthConfig::new(web_config.username.clone(), web_config.password.clone()),
        );

        let ctx = Arc::new(AdminContext {
            store,
            web_store,
            web: Mutex::new(None),
            mediawarp: mediawarp.clone(),
            guard: auth::LoginGuard::default(),
            sessions,
            schema: schema::schema(),
            commands: command_tx,
            status: Mutex::new(RuntimeStatus {
                scheduled_count,
                ..RuntimeStatus::default()
            }),
            runners: Mutex::new(runners),
            alist_clients: Mutex::new(alist_clients),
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

        let supervisor = tokio::spawn(supervise(ctx.clone(), command_rx, Some(scheduler), tz));

        let watcher_ctx = ctx.clone();
        let runtime = Self {
            ctx,
            watcher: Some(spawn_watcher(watcher_ctx)),
            supervisor: Some(supervisor),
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
    tz: chrono_tz::Tz,
) {
    while let Some(command) = commands.recv().await {
        match command {
            AdminCommand::Apply {
                config,
                source,
                reply,
            } => {
                let outcome = apply(&ctx, &mut current, tz, config, source).await;
                let _ = reply.send(outcome);
            }
            AdminCommand::ApplyWeb { web, source, reply } => {
                let outcome = apply_web(&ctx, web, source);
                let _ = reply.send(outcome);
            }
            AdminCommand::MediaWarpRestart { reply } => {
                let config = ctx.store.snapshot().config.mediawarp;
                let outcome = ctx.mediawarp.restart_now(&config).await;
                let _ = reply.send(outcome.map(|report| report.note));
            }
            AdminCommand::Shutdown { reply } => {
                if let Some(mut scheduler) = current.take() {
                    if let Err(err) = scheduler.shutdown().await {
                        warn!(error = %err, "关闭调度器失败");
                    }
                }
                let _ = reply.send(());
                return;
            }
        }
    }

    if let Some(mut scheduler) = current.take() {
        let _ = scheduler.shutdown().await;
    }
}

async fn apply(
    ctx: &Arc<AdminContext>,
    current: &mut Option<JobScheduler>,
    tz: chrono_tz::Tz,
    config: Config,
    source: ReloadSource,
) -> ApplyOutcome {
    let started = Instant::now();

    let running = schedule::running_tasks();
    let current_value = serde_json::to_value(&ctx.store.snapshot().config);
    let next_value = serde_json::to_value(&config);
    let mut locked_tasks = Vec::new();
    let config = if running.is_empty() {
        config
    } else {
        match (current_value, next_value) {
            (Ok(current), Ok(next)) if source == ReloadSource::Panel => {
                let changed = lock::changed_locked(&current, &next, &running);
                if !changed.is_empty() {
                    warn!(tasks = ?changed, "提交改动了运行中任务的配置，已拒绝");
                    return ApplyOutcome::Locked(changed);
                }
                config
            }
            (Ok(current), Ok(mut next)) => {
                locked_tasks = lock::preserve_locked(&current, &mut next, &running);
                match serde_json::from_value::<Config>(next) {
                    Ok(restored) => restored,
                    Err(err) => {
                        let message = format!("恢复运行中任务配置失败: {err}");
                        record_failure(ctx, message.clone(), source);
                        return ApplyOutcome::Failed(message);
                    }
                }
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

    let scheduled = match schedule::create_scheduler(config.clone(), tz).await {
        Ok(result) => result,
        Err(err) => {
            let message = format!("构建调度任务失败: {err}");
            record_failure(ctx, message.clone(), source);
            return ApplyOutcome::Failed(message);
        }
    };
    let (mut scheduler, scheduled_count) = (scheduled.scheduler, scheduled.scheduled_count);
    let (runners_next, alist_clients_next) = (scheduled.runners, scheduled.alist_clients);

    if let Err(err) = scheduler.start().await {
        let message = format!("启动新调度器失败: {err}");
        record_failure(ctx, message.clone(), source);
        return ApplyOutcome::Failed(message);
    }

    let mut mediawarp_note: Option<String> = None;
    match ctx.mediawarp.commit(&config.mediawarp).await {
        Ok(report) if report.changed => mediawarp_note = Some(report.note),
        Ok(_) => {}
        Err(message) => {
            let _ = scheduler.shutdown().await;
            record_failure(ctx, message.clone(), source);
            return ApplyOutcome::Failed(message);
        }
    }

    let version = if source == ReloadSource::Panel {
        match ctx.store.apply(config) {
            Ok(version) => version,
            Err(err) => {
                let message = format!("写入业务配置文件失败: {err}");
                let _ = scheduler.shutdown().await;
                ctx.mediawarp.undo().await;
                record_failure(ctx, message.clone(), source);
                return ApplyOutcome::Failed(message);
            }
        }
    } else {
        ctx.store.adopt(config)
    };

    ctx.mediawarp.finish().await;

    if let Some(mut previous_scheduler) = current.replace(scheduler) {
        if let Err(err) = previous_scheduler.shutdown().await {
            warn!(error = %err, "关闭旧调度器时出错");
        }
    }

    {
        let mut registry = ctx.runners.lock().unwrap_or_else(|err| err.into_inner());
        *registry = runners_next;
    }
    {
        let mut clients = ctx
            .alist_clients
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        *clients = alist_clients_next;
    }

    let warnings = if locked_tasks.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "任务 {} 正在运行，其配置已保留为运行开始时的值；请等任务结束后再修改",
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

fn apply_web(ctx: &Arc<AdminContext>, web: WebConfig, source: ReloadSource) -> ApplyOutcome {
    let started = Instant::now();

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

    let service_changed = !matches!(plan, ServicePlan::Keep);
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
                        let message = format!("启动新的面板监听失败: {err}");
                        record_failure(ctx, message.clone(), source);
                        return ApplyOutcome::Failed(message);
                    }
                }
            }
        }
    };

    let saved = if source == ReloadSource::Panel {
        ctx.web_store
            .apply(web.clone())
            .map_err(|err| format!("写入面板配置文件失败: {err}"))
    } else {
        Ok(ctx.web_store.adopt(web.clone()))
    };

    let version = match saved {
        Ok(version) => version,
        Err(message) => {
            if service_changed {
                let abandoned = {
                    let mut slot = ctx.web.lock().unwrap_or_else(|err| err.into_inner());
                    let current = slot.take();
                    *slot = previous_handle;
                    current
                };
                if let Some(mut handle) = abandoned {
                    handle.stop();
                }
            }
            record_failure(ctx, message.clone(), source);
            return ApplyOutcome::Failed(message);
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

fn watch_loop(ctx: Arc<AdminContext>, stop: Arc<AtomicBool>) {
    info!(
        business = %ctx.config_path.display(),
        web = %ctx.web_config_path.display(),
        interval_secs = WATCH_INTERVAL.as_secs(),
        "已启动配置文件变更监听（按 web.watch_file 实时开关）"
    );

    'watch: while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(WATCH_INTERVAL);
        if stop.load(Ordering::Relaxed) {
            break;
        }

        if !ctx.web_config().watch_file {
            continue;
        }

        if ctx.store.config_changed_on_disk() {
            match Config::load(&ctx.config_path) {
                Ok(config) => {
                    let (reply, receiver) = std_mpsc::sync_channel(1);
                    if ctx
                        .commands
                        .blocking_send(AdminCommand::Apply {
                            config,
                            source: ReloadSource::File,
                            reply,
                        })
                        .is_err()
                    {
                        break 'watch;
                    }

                    match receiver.recv_timeout(APPLY_TIMEOUT) {
                        Ok(ApplyOutcome::Applied(report)) => info!(
                            version = report.version,
                            scheduled_count = report.scheduled_count,
                            "业务配置文件改动已热重载"
                        ),
                        Ok(ApplyOutcome::Rejected(issues)) => warn!(
                            count = issues.len(),
                            "业务配置文件改动未通过校验，已保留当前运行配置"
                        ),
                        Ok(ApplyOutcome::Failed(message)) => {
                            warn!(error = %message, "业务配置应用失败，已保留当前运行配置");
                        }
                        Ok(ApplyOutcome::Locked(tasks)) => {
                            warn!(tasks = ?tasks, "业务配置改动了运行中任务，已保留当前运行配置");
                        }
                        Err(std_mpsc::RecvTimeoutError::Timeout) => {
                            warn!("等待业务配置热重载结果超时，已放弃本次等待");
                        }
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => break 'watch,
                    }
                }
                Err(err) => {
                    warn!(
                        path = %ctx.config_path.display(),
                        error = %err,
                        "检测到业务配置变化，但解析失败，已保留当前运行配置"
                    );
                }
            }
            ctx.store.mark_seen();
        }

        if ctx.web_store.config_changed_on_disk() {
            match WebConfig::load(&ctx.web_config_path) {
                Ok(web) => {
                    let (reply, receiver) = std_mpsc::sync_channel(1);
                    if ctx
                        .commands
                        .blocking_send(AdminCommand::ApplyWeb {
                            web,
                            source: ReloadSource::File,
                            reply,
                        })
                        .is_err()
                    {
                        break 'watch;
                    }

                    match receiver.recv_timeout(APPLY_TIMEOUT) {
                        Ok(ApplyOutcome::Applied(_)) => info!(
                            path = %ctx.web_config_path.display(),
                            "面板配置文件改动已载入并实时生效"
                        ),
                        Ok(ApplyOutcome::Rejected(issues)) => warn!(
                            count = issues.len(),
                            "面板配置文件改动未通过校验，已保留当前运行配置"
                        ),
                        Ok(ApplyOutcome::Failed(message)) => {
                            warn!(error = %message, "面板配置保存失败，已保留当前运行配置");
                        }
                        Ok(ApplyOutcome::Locked(tasks)) => {
                            warn!(tasks = ?tasks, "面板配置改动被锁定，已保留当前运行配置");
                        }
                        Err(std_mpsc::RecvTimeoutError::Timeout) => {
                            warn!("等待面板配置保存结果超时，已放弃本次等待");
                        }
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => break 'watch,
                    }
                }
                Err(err) => {
                    warn!(
                        path = %ctx.web_config_path.display(),
                        error = %err,
                        "检测到面板配置变化，但解析失败，已保留当前运行配置"
                    );
                }
            }
            ctx.web_store.mark_seen();
        }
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

    fn test_context(dir: &std::path::Path, config: Config) -> Arc<AdminContext> {
        let (tx, _rx) = mpsc::channel(1);
        Arc::new(AdminContext {
            store: Arc::new(ConfigStore::new(dir.join("config.yaml"), config)),
            web_store: Arc::new(WebStore::new(dir.join("web.yaml"), WebConfig::default())),
            web: Mutex::new(None),
            mediawarp: Arc::new(Supervisor::new(dir.to_path_buf())),
            guard: auth::LoginGuard::default(),
            sessions: auth::SessionStore::new(),
            schema: serde_json::Value::Null,
            commands: tx,
            status: Mutex::new(RuntimeStatus::default()),
            runners: Mutex::new(schedule::RunRegistry::default()),
            alist_clients: Mutex::new(HashMap::new()),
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
        let outcome = apply(&ctx, &mut None, chrono_tz::UTC, next, ReloadSource::Panel).await;

        match outcome {
            ApplyOutcome::Locked(tasks) => assert_eq!(tasks, vec![key]),
            other => panic!("改动运行中任务应被拒绝，实际得到: {other:?}"),
        }
        assert_eq!(ctx.store.version(), 1, "被拒绝的保存不能推进版本号");
        assert!(!dir.join("config.yaml").exists(), "被拒绝的保存不能写盘");

        drop(slot);
        let mut next = current.clone();
        next.alist2strm_tasks[0].source_dir = "/changed".to_string();
        let outcome = apply(&ctx, &mut None, chrono_tz::UTC, next, ReloadSource::Panel).await;
        assert!(
            !matches!(outcome, ApplyOutcome::Locked(_)),
            "任务结束后不应再被锁定: {outcome:?}"
        );
    }
}
