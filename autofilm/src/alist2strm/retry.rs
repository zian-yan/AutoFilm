
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tokio::fs;
use tracing::warn;

use crate::alist2strm::{errors::Result, protection::sanitize_state_id};

const MAX_ENTRIES: usize = 5_000;

#[derive(Debug, Default, Deserialize, Serialize)]
struct RetryState {
    updated: String,
    dirs: Vec<String>,
}

#[derive(Debug)]
pub(super) struct RetryDirs {
    state_file: PathBuf,
    dirs: HashSet<String>,
}

impl RetryDirs {
    pub(super) async fn load(target_dir: &Path, task_id: &str) -> Self {
        let state_file = state_file_path(target_dir, task_id);
        let dirs = match fs::read(&state_file).await {
            Ok(content) => match serde_json::from_slice::<RetryState>(&content) {
                Ok(state) => state.dirs.into_iter().collect(),
                Err(err) => {
                    warn!(
                        "待重扫记录解析失败，本轮按无记录处理（{}）: {err}",
                        state_file.display()
                    );
                    HashSet::new()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
            Err(err) => {
                warn!("读取待重扫记录失败（{}）: {err}", state_file.display());
                HashSet::new()
            }
        };
        Self { state_file, dirs }
    }

    pub(super) fn empty() -> Self {
        Self {
            state_file: PathBuf::new(),
            dirs: HashSet::new(),
        }
    }

    pub(super) fn contains(&self, dir: &str) -> bool {
        self.dirs.contains(dir)
    }

    pub(super) fn has_pending_under(&self, dir: &str) -> bool {
        let prefix = format!("{}/", dir.trim_end_matches('/'));
        self.dirs.iter().any(|pending| pending.starts_with(&prefix))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.dirs.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.dirs.len()
    }

    pub(super) async fn replace(&self, failed: &HashSet<String>) -> Result<()> {
        if failed.is_empty() {
            match fs::remove_file(&self.state_file).await {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => warn!("删除待重扫记录失败（{}）: {err}", self.state_file.display()),
            }
            return Ok(());
        }

        let mut dirs: Vec<String> = failed.iter().cloned().collect();
        dirs.sort();
        if dirs.len() > MAX_ENTRIES {
            warn!(
                kept = MAX_ENTRIES,
                total = dirs.len(),
                "待重扫目录过多，已截断"
            );
            dirs.truncate(MAX_ENTRIES);
        }

        let state = RetryState {
            updated: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs().to_string())
                .unwrap_or_else(|_| "0".to_string()),
            dirs,
        };

        if let Some(parent) = self.state_file.parent() {
            fs::create_dir_all(parent).await?;
        }
        let temp_file = self.state_file.with_extension("tmp");
        fs::write(&temp_file, serde_json::to_vec_pretty(&state)?).await?;
        fs::rename(&temp_file, &self.state_file).await?;
        Ok(())
    }
}

fn state_file_path(target_dir: &Path, task_id: &str) -> PathBuf {
    target_dir.join(format!(
        ".autofilm_retry_{}.json",
        sanitize_state_id(task_id)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "autofilm-retry-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[tokio::test]
    async fn missing_state_file_means_nothing_to_rescan() {
        let root = temp_dir("missing");
        let retry = RetryDirs::load(&root, "电影").await;
        assert!(retry.is_empty());
        assert!(!retry.contains("/媒体库/电影/某目录"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn records_survive_reload_and_clear_on_success() {
        let root = temp_dir("roundtrip");
        let retry = RetryDirs::load(&root, "电影").await;

        let failed: HashSet<String> = ["/媒体库/电影/甲", "/媒体库/电影/乙"]
            .into_iter()
            .map(str::to_string)
            .collect();
        retry.replace(&failed).await.unwrap();

        let reloaded = RetryDirs::load(&root, "电影").await;
        assert_eq!(reloaded.len(), 2);
        assert!(reloaded.contains("/媒体库/电影/甲"));
        assert!(reloaded.contains("/媒体库/电影/乙"));

        reloaded.replace(&HashSet::new()).await.unwrap();
        let cleared = RetryDirs::load(&root, "电影").await;
        assert!(cleared.is_empty());
        assert!(!state_file_path(&root, "电影").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn tasks_do_not_share_state_files() {
        let root = temp_dir("isolated");
        let failed: HashSet<String> = ["/a".to_string()].into_iter().collect();
        RetryDirs::load(&root, "任务A")
            .await
            .replace(&failed)
            .await
            .unwrap();

        assert!(RetryDirs::load(&root, "任务B").await.is_empty());
        assert_eq!(RetryDirs::load(&root, "任务A").await.len(), 1);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn detects_pending_descendants_without_prefix_false_positive() {
        let retry = RetryDirs {
            state_file: PathBuf::new(),
            dirs: ["/a/b/c".to_string()].into_iter().collect(),
        };
        assert!(retry.contains("/a/b/c"));
        assert!(retry.has_pending_under("/a"));
        assert!(retry.has_pending_under("/a/b"));
        assert!(retry.has_pending_under("/a/b/"));
        assert!(!retry.has_pending_under("/a/bc"));
        assert!(!retry.has_pending_under("/x"));
    }

    #[tokio::test]
    async fn corrupted_state_is_ignored() {
        let root = temp_dir("corrupted");
        let path = state_file_path(&root, "../../坏任务");
        std::fs::write(&path, b"{ not json").unwrap();

        let retry = RetryDirs::load(&root, "../../坏任务").await;
        assert!(retry.is_empty(), "坏状态文件不应阻塞任务");
        assert_eq!(path.parent(), Some(root.as_path()));
        std::fs::remove_dir_all(&root).ok();
    }
}
