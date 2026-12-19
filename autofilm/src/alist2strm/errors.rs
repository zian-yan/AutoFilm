use std::path::PathBuf;

use reqwest::StatusCode;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("alist client error: {0}")]
    Alist(#[from] alist::ClientError),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("regex error: {0}")]
    Regex(#[from] regex::Error),
    #[error("download failed with status {status}: {url}")]
    DownloadStatus { status: StatusCode, url: String },
    #[error("下载体积超过上限（{size} > {limit} 字节）: {url}")]
    DownloadTooLarge { size: u64, limit: u64, url: String },
    #[error("计算出的本地路径不在目标目录内: {path}")]
    UnsafeLocalPath { path: PathBuf },
    #[error("远端路径不在任务扫描目录内: {path}")]
    UnsafeRemotePath { path: String },
    #[error("输出目录正被另一个生成或 STRM 改写任务占用，已跳过本次运行")]
    OutputBusy,
}
