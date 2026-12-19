//! 进程内协调会修改同一输出目录的任务：STRM 生成/清理与地址改写不能交叉写。
//! 目录按词法绝对路径比较；父子目录也视为冲突，Windows 上忽略大小写。
use std::{
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

use tokio::sync::Notify;

#[derive(Clone)]
struct Lease {
    kind: LeaseKind,
}

#[derive(Clone)]
enum LeaseKind {
    Dirs(Vec<PathBuf>),
    Key(String),
}

#[derive(Default)]
struct State {
    leases: Vec<Lease>,
}

#[derive(Clone)]
pub struct OutputLock {
    state: Arc<Mutex<State>>,
    notify: Arc<Notify>,
}

impl Default for OutputLock {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            notify: Arc::new(Notify::new()),
        }
    }
}

pub struct LeaseGuard {
    state: Arc<Mutex<State>>,
    notify: Arc<Notify>,
    lease: Lease,
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) =
                state
                    .leases
                    .iter()
                    .position(|item| match (&item.kind, &self.lease.kind) {
                        (LeaseKind::Key(a), LeaseKind::Key(b)) => a == b,
                        (LeaseKind::Dirs(a), LeaseKind::Dirs(b)) => a == b,
                        _ => false,
                    })
            {
                state.leases.remove(pos);
            }
        }
        self.notify.notify_waiters();
    }
}

impl OutputLock {
    /// 规范化路径，不访问文件系统（目标目录可能尚未创建）。
    fn normalize_dir(path: &Path) -> PathBuf {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        };
        let mut normalized = PathBuf::new();
        for component in absolute.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    normalized.pop();
                }
                Component::Normal(part) => {
                    #[cfg(windows)]
                    normalized.push(part.to_string_lossy().to_lowercase());
                    #[cfg(not(windows))]
                    normalized.push(part);
                }
                Component::RootDir => normalized.push(component.as_os_str()),
                Component::Prefix(_) => {
                    #[cfg(windows)]
                    normalized.push(component.as_os_str().to_string_lossy().to_lowercase());
                    #[cfg(not(windows))]
                    normalized.push(component.as_os_str());
                }
            }
        }
        normalized
    }

    fn dirs_conflict(a: &Path, b: &Path) -> bool {
        a == b
            || (a.starts_with(b)
                && a.strip_prefix(b)
                    .is_ok_and(|rest| rest.components().next().is_some()))
            || (b.starts_with(a)
                && b.strip_prefix(a)
                    .is_ok_and(|rest| rest.components().next().is_some()))
    }

    fn conflicts(state: &State, candidate: &LeaseKind) -> bool {
        state
            .leases
            .iter()
            .any(|lease| match (&lease.kind, candidate) {
                (LeaseKind::Dirs(a), LeaseKind::Dirs(b)) => a
                    .iter()
                    .any(|left| b.iter().any(|right| Self::dirs_conflict(left, right))),
                (LeaseKind::Key(a), LeaseKind::Key(b)) => a == b,
                _ => false,
            })
    }

    fn try_insert(&self, lease: Lease) -> Option<LeaseGuard> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if Self::conflicts(&state, &lease.kind) {
            return None;
        }
        state.leases.push(lease.clone());
        Some(LeaseGuard {
            state: Arc::clone(&self.state),
            notify: Arc::clone(&self.notify),
            lease,
        })
    }

    /// 非阻塞申请一组输出目录；任务冲突时调用方应跳过本轮，而不是排队堵住调度器。
    pub fn try_acquire_dirs<I>(&self, dirs: I) -> Option<LeaseGuard>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        let mut normalized: Vec<PathBuf> =
            dirs.into_iter().map(|p| Self::normalize_dir(&p)).collect();
        normalized.sort();
        normalized.dedup();
        if normalized.is_empty() {
            return None;
        }
        self.try_insert(Lease {
            kind: LeaseKind::Dirs(normalized),
        })
    }

    /// 精确互斥键（例如 AList 服务 + 挂载路径），阻塞等待直到前一个读改写完成。
    pub async fn acquire_key(&self, key: String) -> LeaseGuard {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // 先注册等待者再检查占用来避免“刚释放就错过通知”的丢唤醒死锁。
            notified.as_mut().enable();
            if let Some(guard) = self.try_insert(Lease {
                kind: LeaseKind::Key(key.clone()),
            }) {
                return guard;
            }
            notified.await;
        }
    }
}

/// 进程级共享输出目录门禁，确保调度器和插件看到同一份占用状态。
pub fn output_lock() -> &'static OutputLock {
    static LOCK: std::sync::OnceLock<OutputLock> = std::sync::OnceLock::new();
    LOCK.get_or_init(OutputLock::default)
}

pub fn normalize_dir_key(path: &Path) -> String {
    OutputLock::normalize_dir(path)
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicts_for_same_nested_and_parent_dirs_and_releases() {
        let lock = OutputLock::default();
        let root = std::env::temp_dir().join(format!("autofilm-lock-{}", std::process::id()));
        let child = root.join("movies").join("sub");
        // 同名根下没有父子关系（不能用仅共享字符串前缀的 movies2 当作兄弟）。
        let sibling = root.join("other");
        let first = lock.try_acquire_dirs([root.join("movies")]).expect("first");
        assert!(lock.try_acquire_dirs([child.clone()]).is_none());
        assert!(lock.try_acquire_dirs([root.join("movies")]).is_none());
        assert!(lock.try_acquire_dirs([sibling.clone()]).is_some());
        drop(first);
        assert!(lock.try_acquire_dirs([child]).is_some());
    }

    #[tokio::test]
    async fn key_waits_until_release() {
        let lock = Arc::new(OutputLock::default());
        let first = lock.acquire_key("alist:/Anime".into()).await;
        let second_lock = Arc::clone(&lock);
        let waiter =
            tokio::spawn(async move { second_lock.acquire_key("alist:/Anime".into()).await });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        drop(first);
        let _second = waiter.await.expect("waiter should finish");
    }
}
