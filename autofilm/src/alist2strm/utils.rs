use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use tokio::fs;
use tracing::{debug, info};

use crate::alist2strm::errors::Result;

const INTERNAL_FILE_PREFIX: &str = ".autofilm_";

pub(super) fn is_internal_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(INTERNAL_FILE_PREFIX))
}

pub(super) fn companion_file_is_stale(
    metadata: &std::fs::Metadata,
    remote_size: u64,
    remote_timestamps: &[i64],
) -> bool {
    if metadata.len() < remote_size {
        return true;
    }
    if let Ok(modified) = metadata.modified() {
        if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
            let local_timestamp = duration.as_secs() as i64;
            if remote_timestamps.contains(&local_timestamp) {
                return false;
            }
            let newest = remote_timestamps.iter().copied().max().unwrap_or(i64::MIN);
            return local_timestamp < newest;
        }
    }
    false
}

pub(super) async fn collect_local_files(
    target_dir: &Path,
    flatten_mode: bool,
) -> Result<HashSet<PathBuf>> {
    let mut files = HashSet::new();
    if !fs::try_exists(target_dir).await? {
        return Ok(files);
    }

    if flatten_mode {
        let mut entries = fs::read_dir(target_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if entry.file_type().await?.is_file() && !is_internal_file(&path) {
                files.insert(path);
            }
        }
        return Ok(files);
    }

    let mut dirs = vec![target_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let mut entries = fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let file_type = entry.file_type().await?;
            let path = entry.path();
            if file_type.is_dir() {
                dirs.push(path);
            } else if file_type.is_file() && !is_internal_file(&path) {
                files.insert(path);
            }
        }
    }
    Ok(files)
}

pub(super) async fn remove_empty_parents(
    parent: Option<&Path>,
    target_dir: &Path,
    visited: &mut HashSet<PathBuf>,
) -> Result<()> {
    let mut current = parent.map(Path::to_path_buf);
    while let Some(dir) = current {
        if dir == target_dir || !dir.starts_with(target_dir) {
            break;
        }
        if !visited.insert(dir.clone()) {
            break;
        }

        let mut entries = match fs::read_dir(&dir).await {
            Ok(entries) => entries,
            Err(err) => {
                debug!(path = %dir.display(), error = %err, "读取目录失败，停止清理空目录");
                break;
            }
        };
        match entries.next_entry().await {
            Ok(None) => {}
            Ok(Some(_)) => break,
            Err(err) => {
                debug!(path = %dir.display(), error = %err, "读取目录项失败，停止清理空目录");
                break;
            }
        }

        if let Err(err) = fs::remove_dir(&dir).await {
            debug!(path = %dir.display(), error = %err, "删除空目录失败，停止清理");
            break;
        }
        info!("删除空目录: {}", dir.display());
        current = dir.parent().map(Path::to_path_buf);
    }
    Ok(())
}
