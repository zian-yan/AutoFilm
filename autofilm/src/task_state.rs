//! 面板触发任务的服务器端运行记录。
//!
//! 前端不再靠「上次轮询看到 running」猜测任务是否结束：即使任务在两次轮询之间
//! 完成，最新运行记录仍然保留终态，面板能据此解除按钮锁定。

use std::{
    collections::HashMap,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Queued,
    Running,
    Finished,
    Failed,
    Cancelled,
}

impl RunState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RunRecord {
    pub run_id: u64,
    pub module: String,
    pub task_id: String,
    pub key: String,
    pub state: RunState,
    pub queued_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error: Option<String>,
}

struct Tracker {
    next_id: AtomicU64,
    records: Mutex<HashMap<String, RunRecord>>,
}

fn tracker() -> &'static Tracker {
    static TRACKER: OnceLock<Tracker> = OnceLock::new();
    TRACKER.get_or_init(|| Tracker {
        next_id: AtomicU64::new(1),
        records: Mutex::new(HashMap::new()),
    })
}

fn now_rfc3339() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// 进程启动标识：服务器重启后即使 run_id 重新从 1 开始，前端也能发现并丢弃旧 pending。
pub fn boot_id() -> String {
    static BOOT_ID: OnceLock<String> = OnceLock::new();
    BOOT_ID
        .get_or_init(|| {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            format!("{}-{nanos}", std::process::id())
        })
        .clone()
}

pub fn key(module: &str, id: &str) -> String {
    format!("{module}:{id}")
}

/// 分配一个新的运行记录（排队态）。旧终态被新运行覆盖，前端据此识别更新后的运行。
pub fn queue(module: &str, task_id: &str) -> RunRecord {
    let t = tracker();
    let run_id = t.next_id.fetch_add(1, Ordering::Relaxed);
    let key = key(module, task_id);
    let record = RunRecord {
        run_id,
        module: module.to_string(),
        task_id: task_id.to_string(),
        key: key.clone(),
        state: RunState::Queued,
        queued_at: now_rfc3339(),
        started_at: None,
        finished_at: None,
        error: None,
    };
    let mut records = t.records.lock().unwrap_or_else(|e| e.into_inner());
    records.insert(key, record.clone());
    record
}

fn update(run_id: u64, f: impl FnOnce(&mut RunRecord)) {
    let mut records = tracker().records.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(record) = records.values_mut().find(|r| r.run_id == run_id) {
        f(record);
    }
}

pub fn mark_running(run_id: u64) {
    update(run_id, |r| {
        r.state = RunState::Running;
        r.started_at = Some(now_rfc3339());
    });
}

pub fn finish(run_id: u64, state: RunState, error: Option<String>) {
    debug_assert!(!state.is_active());
    update(run_id, |r| {
        r.state = state;
        r.finished_at = Some(now_rfc3339());
        r.error = error;
    });
}

pub fn records() -> Vec<RunRecord> {
    let mut list: Vec<RunRecord> = tracker()
        .records
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect();
    list.sort_by_key(|r| r.run_id);
    list
}

/// 当前活动任务键（排队 + 运行），供配置锁、运行状态和日志弹窗共用。
pub fn active_keys() -> Vec<String> {
    let mut keys: Vec<String> = tracker()
        .records
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|r| r.state.is_active())
        .map(|r| r.key.clone())
        .collect();
    keys.sort();
    keys
}

pub fn is_active(key: &str) -> bool {
    tracker()
        .records
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .is_some_and(|r| r.state.is_active())
}

/// 配置里已不存在的任务不再出现在运行状态中；运行中的键始终保留。
pub fn prune(active_task_keys: &[String]) {
    tracker()
        .records
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|key, record| record.state.is_active() || active_task_keys.contains(key));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_run_remains_visible_and_is_replaced_by_next_run() {
        let first = queue("alist2strm", "short-task");
        assert!(is_active(&first.key));
        mark_running(first.run_id);
        finish(first.run_id, RunState::Finished, None);
        assert!(!is_active(&first.key));
        let snapshot = records();
        let saved = snapshot.iter().find(|r| r.run_id == first.run_id).unwrap();
        assert_eq!(saved.state, RunState::Finished);
        let second = queue("alist2strm", "short-task");
        assert!(second.run_id > first.run_id);
        assert!(is_active(&second.key));
        finish(second.run_id, RunState::Failed, Some("boom".into()));
        prune(&["alist2strm:short-task".into()]);
        assert!(records().iter().any(|r| r.run_id == second.run_id));
        prune(&[]);
        assert!(!records().iter().any(|r| r.run_id == second.run_id));
    }
}
