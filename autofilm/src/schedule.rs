pub(crate) mod utils;

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use croner::parser::{CronParser, Seconds};
use tokio_cron_scheduler::{Job, JobScheduler, JobSchedulerError};
use tracing::{Instrument, debug, error, info, warn};

use crate::{
    alist2strm::Alist2Strm, ani2alist::Ani2Alist, config::Config, library_poster::LibraryPoster,
    task_log,
};

pub const MODULE_ALIST2STRM: &str = "alist2strm";
pub const MODULE_ANI2ALIST: &str = "ani2alist";
pub const MODULE_LIBRARY_POSTER: &str = "library_poster";

/// 任务体返回是否实际执行（被互斥锁跳过时返回 false，不计入成功执行）。
pub type RunFuture = Pin<Box<dyn Future<Output = bool> + Send>>;

pub type RunFn = Arc<dyn Fn() -> RunFuture + Send + Sync>;

pub type RunDirFn = Arc<dyn Fn(String) -> RunFuture + Send + Sync>;

#[derive(Clone)]
pub struct RegisteredTask {
    pub module: &'static str,
    pub id: String,
    pub run: RunFn,
    pub run_dir: Option<RunDirFn>,
}

#[derive(Clone, Default)]
pub struct RunRegistry {
    tasks: Arc<Mutex<HashMap<String, RegisteredTask>>>,
}

impl RunRegistry {
    fn key(module: &str, id: &str) -> String {
        format!("{module}:{id}")
    }

    fn insert(&self, task: RegisteredTask) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|err| err.into_inner());
        tasks.insert(Self::key(task.module, &task.id), task);
    }

    pub fn get(&self, module: &str, id: &str) -> Option<RegisteredTask> {
        let tasks = self.tasks.lock().unwrap_or_else(|err| err.into_inner());
        tasks.get(&Self::key(module, id)).cloned()
    }

    pub fn by_module(&self, module: &str) -> Vec<RegisteredTask> {
        let tasks = self.tasks.lock().unwrap_or_else(|err| err.into_inner());
        tasks
            .values()
            .filter(|task| task.module == module)
            .cloned()
            .collect()
    }

    pub fn keys(&self) -> Vec<String> {
        let tasks = self.tasks.lock().unwrap_or_else(|err| err.into_inner());
        tasks.keys().cloned().collect()
    }
}

pub fn next_run_at(cron: &str, tz: Tz) -> Option<DateTime<Tz>> {
    let schedule = CronParser::builder()
        .seconds(Seconds::Required)
        .dom_and_dow(true)
        .build()
        .parse(cron)
        .ok()?;
    let now = Utc::now().with_timezone(&tz);
    schedule.find_next_occurrence(&now, false).ok()
}

pub fn running_tasks() -> Vec<String> {
    utils::running_keys()
}

/// 所有尚未结束的面板触发任务（排队与执行中），配置锁定必须覆盖两者。
pub fn active_tasks() -> Vec<String> {
    let mut keys = running_tasks();
    keys.extend(crate::task_state::active_keys());
    keys.sort();
    keys.dedup();
    keys
}

fn with_task_log(run: RunFn, key: String) -> RunFn {
    Arc::new(move || -> RunFuture {
        let future = run();
        Box::pin(future.instrument(task_log::task_span(&key)))
    })
}

fn with_task_log_dir(run: RunDirFn, key: String) -> RunDirFn {
    Arc::new(move |dir: String| -> RunFuture {
        let future = run(dir);
        Box::pin(future.instrument(task_log::task_span(&key)))
    })
}

pub struct Scheduled {
    pub scheduler: JobScheduler,
    pub scheduled_count: usize,
    pub runners: RunRegistry,
    pub alist_clients: HashMap<String, (Arc<alist::Client>, String)>,
    pub gate: Arc<crate::dispatch::DispatchGate>,
}

pub async fn create_scheduler(config: Config, tz: Tz) -> Result<Scheduled, JobSchedulerError> {
    let scheduler = JobScheduler::new().await?;
    let registry = RunRegistry::default();
    let gate = crate::dispatch::DispatchGate::new();
    let mut scheduled_count = 0usize;

    let alist_clients = utils::create_alist_clients(&config.alist).await;
    let media_server_clients = utils::create_media_server_clients(&config.media_servers);

    let mut alist2strm_scheduled_count = 0usize;
    let alist2strm_settings = config.alist2strm.clone();
    for task in config.alist2strm_tasks {
        let task_id = task.id.clone();
        let cron = task.cron.clone();

        let Some((client, server_url)) = alist_clients.get(&task.alist) else {
            error!(
                task_id = %task_id,
                alist = %task.alist,
                "Alist2Strm 任务引用的 AList 客户端不存在，已跳过任务"
            );
            continue;
        };

        if cron.is_none() {
            warn!(task_id = %task_id, "Alist2Strm 任务未设置 cron，只能手动运行");
        }

        debug!(
            task_id = %task_id,
            alist = %task.alist,
            source_dir = %task.source_dir,
            target_dir = %task.target_dir.display(),
            "成功解析 Alist2Strm 任务配置"
        );

        let runner = Arc::new(Alist2Strm::new(
            task,
            alist2strm_settings.clone(),
            client.clone(),
            server_url.clone(),
        ));
        let guard = utils::shared_guard(&format!("{MODULE_ALIST2STRM}:{task_id}"));
        let run: RunFn = {
            let runner = runner.clone();
            let guard = guard.clone();
            let task_id = task_id.clone();
            let gate = gate.clone();
            Arc::new(move || {
                let runner = runner.clone();
                let guard = guard.clone();
                let task_id = task_id.clone();
                let gate = gate.clone();
                Box::pin(async move {
                    let Some(_dispatch) = gate.begin() else {
                        warn!(task_id = %task_id, "调度器已暂停派发，跳过本次执行");
                        return false;
                    };
                    let Some(_slot) = guard.try_acquire() else {
                        warn!("上一次任务仍在运行，跳过本次执行: {task_id}");
                        return false;
                    };
                    match runner.run().await {
                        Err(crate::alist2strm::Error::OutputBusy) => {
                            warn!(task_id = %task_id, "输出目录正被 STRM 改写或其它生成任务占用，跳过本次执行");
                            return false;
                        }
                        Err(err) => {
                            error!("任务失败: {task_id}（{err}）");
                        }
                        Ok(summary) => {
                            debug!(
                               task_id = %summary.task_id,
                               source_dir = %summary.source_dir,
                               target_dir = %summary.target_dir.display(),
                               start_time = %&summary.start_time.with_timezone(&tz),
                               end_time = %&summary.end_time.with_timezone(&tz),
                               duration = ?summary.duration,
                               scanned_dir_count = summary.scanned_dir_count,
                               skipped_dir_count = summary.skipped_dir_count,
                               failed_dir_count = summary.failed_dir_count,
                               discovered_file_count = summary.discovered_file_count,
                               matched_file_count = summary.matched_file_count,
                               filtered_file_count = summary.filtered_file_count,
                               bdmv_collection_count = summary.bdmv_collection_count,
                               bdmv_selected_count = summary.bdmv_selected_count,
                               strm_created_count = summary.strm_created_count,
                               strm_updated_count = summary.strm_updated_count,
                               strm_skipped_count = summary.strm_skipped_count,
                               attachment_downloaded_count = summary.attachment_downloaded_count,
                               attachment_updated_count = summary.attachment_updated_count,
                               attachment_skipped_count = summary.attachment_skipped_count,
                               local_deleted_count = summary.local_deleted_count,
                               local_delete_ignored_count = summary.local_delete_ignored_count,
                               failed_path_count = summary.failed_path_count,
                               "Alist2Strm 任务统计明细"
                            );
                        }
                    }
                    true
                })
            })
        };
        let run = with_task_log(run, task_log::task_key(MODULE_ALIST2STRM, &task_id));

        let run_dir: RunDirFn = {
            let runner = runner.clone();
            let guard = guard.clone();
            let task_id = task_id.clone();
            let gate = gate.clone();
            Arc::new(move |dir: String| {
                let runner = runner.clone();
                let guard = guard.clone();
                let task_id = task_id.clone();
                let gate = gate.clone();
                Box::pin(async move {
                    let Some(_dispatch) = gate.begin() else {
                        warn!("调度器已暂停派发，跳过子树局部运行: {task_id}");
                        return false;
                    };
                    let Some(_slot) = guard.try_acquire() else {
                        warn!("上一次任务仍在运行，跳过子树局部运行: {task_id}");
                        return false;
                    };
                    info!("子树局部运行开始: 任务 {task_id}，目录 {dir}");
                    match runner.run_dir(&dir).await {
                        Err(err) => error!("子树局部运行失败: {task_id}（{dir}）: {err}"),
                        Ok(_) => info!("子树局部运行完成: {task_id}（{dir}）"),
                    }
                    true
                })
            })
        };
        let run_dir = with_task_log_dir(run_dir, task_log::task_key(MODULE_ALIST2STRM, &task_id));

        registry.insert(RegisteredTask {
            module: MODULE_ALIST2STRM,
            id: task_id.clone(),
            run: run.clone(),
            run_dir: Some(run_dir),
        });

        if let Some(cron) = cron {
            info!(task_id = %task_id, cron = %cron, "添加 Alist2Strm 定时任务");
            scheduler
                .add(Job::new_async_tz(cron, tz, move |_uuid, _lock| {
                    let run = run.clone();
                    Box::pin(async move {
                        let _ = run().await;
                    })
                })?)
                .await?;
            alist2strm_scheduled_count += 1;
            scheduled_count += 1;
        }
    }

    info!(
        module = "Alist2Strm",
        scheduled_count = alist2strm_scheduled_count,
        "子任务调度完成"
    );

    let mut ani2alist_scheduled_count = 0usize;
    for task in config.ani2alist_tasks {
        let task_id = task.id.clone();
        let cron = task.cron.clone();

        let Some((client, _server_url)) = alist_clients.get(&task.alist) else {
            error!(
                task_id = %task_id,
                alist = %task.alist,
                "Ani2Alist 任务引用的 AList 客户端不存在，已跳过任务"
            );
            continue;
        };

        if cron.is_none() {
            warn!(task_id = %task_id, "Ani2Alist 任务未设置 cron，只能手动运行");
        }

        debug!(
            task_id = %task_id,
            alist = %task.alist,
            target_dir = %task.target_dir,
            "成功解析 Ani2Alist 任务配置"
        );

        let runner = Arc::new(Ani2Alist::new(task, client.clone(), tz));
        let guard = utils::shared_guard(&format!("{MODULE_ANI2ALIST}:{task_id}"));
        let run: RunFn = {
            let runner = runner.clone();
            let guard = guard.clone();
            let task_id = task_id.clone();
            let gate = gate.clone();
            Arc::new(move || {
                let runner = runner.clone();
                let guard = guard.clone();
                let task_id = task_id.clone();
                let gate = gate.clone();
                Box::pin(async move {
                    let Some(_dispatch) = gate.begin() else {
                        warn!(task_id = %task_id, "调度器已暂停派发，跳过本次执行");
                        return false;
                    };
                    let Some(_slot) = guard.try_acquire() else {
                        warn!(
                            task_id = %task_id,
                            "上一次 Ani2Alist 任务仍在运行，跳过本次执行"
                        );
                        return false;
                    };
                    info!(task_id = %task_id, "开始执行 Ani2Alist 任务");
                    match runner.run().await {
                        Err(err) => {
                            error!(task_id = %task_id, error = %err, "Ani2Alist 任务失败");
                        }
                        Ok(()) => {
                            info!(task_id = %task_id, "Ani2Alist 任务完成");
                        }
                    }
                    true
                })
            })
        };
        let run = with_task_log(run, task_log::task_key(MODULE_ANI2ALIST, &task_id));

        registry.insert(RegisteredTask {
            module: MODULE_ANI2ALIST,
            id: task_id.clone(),
            run: run.clone(),
            run_dir: None,
        });

        if let Some(cron) = cron {
            info!(task_id = %task_id, cron = %cron, "添加 Ani2Alist 定时任务");
            scheduler
                .add(Job::new_async_tz(cron, tz, move |_uuid, _lock| {
                    let run = run.clone();
                    Box::pin(async move {
                        let _ = run().await;
                    })
                })?)
                .await?;
            ani2alist_scheduled_count += 1;
            scheduled_count += 1;
        }
    }

    info!(
        module = "Ani2Alist",
        scheduled_count = ani2alist_scheduled_count,
        "子任务调度完成"
    );

    let mut library_poster_scheduled_count = 0usize;
    for task in config.library_poster_tasks {
        let task_id = task.id.clone();
        let cron = task.cron.clone();

        let Some(client) = media_server_clients.get(&task.server) else {
            error!(
                task_id = %task_id,
                server = %task.server,
                "LibraryPoster 任务引用的媒体服务器不存在，已跳过任务"
            );
            continue;
        };
        let runner = match LibraryPoster::new(task, client.clone()) {
            Ok(runner) => Arc::new(runner),
            Err(err) => {
                error!(
                    task_id = %task_id,
                    error = %err,
                    "初始化 LibraryPoster 任务失败，已跳过任务"
                );
                continue;
            }
        };

        if cron.is_none() {
            warn!(task_id = %task_id, "LibraryPoster 任务未设置 cron，只能手动运行");
        }

        let guard = utils::shared_guard(&format!("{MODULE_LIBRARY_POSTER}:{task_id}"));
        let run: RunFn = {
            let runner = runner.clone();
            let guard = guard.clone();
            let task_id = task_id.clone();
            let gate = gate.clone();
            Arc::new(move || {
                let runner = runner.clone();
                let guard = guard.clone();
                let task_id = task_id.clone();
                let gate = gate.clone();
                Box::pin(async move {
                    let Some(_dispatch) = gate.begin() else {
                        warn!(task_id = %task_id, "调度器已暂停派发，跳过本次执行");
                        return false;
                    };
                    let Some(_slot) = guard.try_acquire() else {
                        warn!(
                            task_id = %task_id,
                            "上一次 LibraryPoster 任务仍在运行，跳过本次执行"
                        );
                        return false;
                    };
                    info!(task_id = %task_id, "开始执行 LibraryPoster 任务");
                    match runner.run().await {
                        Ok(summary) => {
                            info!(
                                task_id = %summary.task_id,
                                library_count = summary.library_count,
                                succeeded_count = summary.succeeded_count,
                                failed_count = summary.failed_count,
                                downloaded_image_count = summary.downloaded_image_count,
                                generated_count = summary.generated_count,
                                saved_count = summary.saved_count,
                                uploaded_count = summary.uploaded_count,
                                "LibraryPoster 任务完成"
                            );
                        }
                        Err(err) => {
                            error!(
                                task_id = %task_id,
                                error = %err,
                                "LibraryPoster 任务失败"
                            );
                        }
                    }
                    true
                })
            })
        };
        let run = with_task_log(run, task_log::task_key(MODULE_LIBRARY_POSTER, &task_id));

        registry.insert(RegisteredTask {
            module: MODULE_LIBRARY_POSTER,
            id: task_id.clone(),
            run: run.clone(),
            run_dir: None,
        });

        if let Some(cron) = cron {
            info!(task_id = %task_id, cron = %cron, "添加 LibraryPoster 定时任务");
            scheduler
                .add(Job::new_async_tz(cron, tz, move |_uuid, _lock| {
                    let run = run.clone();
                    Box::pin(async move {
                        let _ = run().await;
                    })
                })?)
                .await?;
            library_poster_scheduled_count += 1;
            scheduled_count += 1;
        }
    }

    info!(
        module = "LibraryPoster",
        scheduled_count = library_poster_scheduled_count,
        "子任务调度完成"
    );
    info!(scheduled_count, "全部子任务调度完成");

    let active_keys = registry.keys();
    utils::prune_guards(&active_keys);
    task_log::prune(&active_keys);

    Ok(Scheduled {
        scheduler,
        scheduled_count,
        runners: registry,
        alist_clients,
        gate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noop_task(module: &'static str, id: &str) -> RegisteredTask {
        RegisteredTask {
            module,
            id: id.to_string(),
            run: Arc::new(|| Box::pin(async { true })),
            run_dir: None,
        }
    }

    #[test]
    fn registry_isolates_modules_with_same_id() {
        let registry = RunRegistry::default();
        registry.insert(noop_task(MODULE_ALIST2STRM, "国产剧"));
        registry.insert(noop_task(MODULE_ANI2ALIST, "国产剧"));

        assert!(registry.get(MODULE_ALIST2STRM, "国产剧").is_some());
        assert!(registry.get(MODULE_ANI2ALIST, "国产剧").is_some());
        assert!(registry.get(MODULE_LIBRARY_POSTER, "国产剧").is_none());
        assert_eq!(registry.by_module(MODULE_ALIST2STRM).len(), 1);
    }

    #[test]
    fn next_run_matches_six_field_cron() {
        let tz = chrono_tz::Asia::Shanghai;
        let next = next_run_at("0 0 20 * * *", tz).expect("合法的 6 段 cron 应能算出下次运行");
        assert_eq!(next.timezone(), tz);
        assert_eq!(next.format("%M:%S").to_string(), "00:00");
    }

    #[test]
    fn next_run_returns_none_for_invalid_cron() {
        assert!(next_run_at("这不是 cron", chrono_tz::Asia::Shanghai).is_none());
    }
}
