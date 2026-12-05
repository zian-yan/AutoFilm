pub mod archive;
pub mod upload;

use reqwest::Method;

use super::Client;
use crate::{
    error::Result,
    models::{
        common::PageResp,
        fs::{
            AddOfflineDownloadReq, BatchRenameReq, DirResp, DirsReq, FsGetReq, FsGetResp,
            FsListReq, FsListResp, MkdirReq, MoveCopyReq, RecursiveMoveReq, RegexRenameReq,
            RemoveEmptyDirectoryReq, RemoveReq, RenameReq, SearchReq, SearchResp, TasksResp,
        },
    },
};

impl Client {
    pub async fn fs_list(&self, req: FsListReq) -> Result<FsListResp> {
        self.request(Method::POST, "/fs/list", Some(&req), false)
            .await
    }

    pub async fn fs_get(&self, req: FsGetReq) -> Result<FsGetResp> {
        self.request(Method::POST, "/fs/get", Some(&req), false)
            .await
    }

    pub async fn fs_dirs(&self, req: DirsReq) -> Result<Vec<DirResp>> {
        self.request(Method::POST, "/fs/dirs", Some(&req), false)
            .await
    }

    pub async fn fs_search(&self, req: SearchReq) -> Result<PageResp<SearchResp>> {
        self.request(Method::POST, "/fs/search", Some(&req), false)
            .await
    }

    pub async fn mkdir(&self, path: impl Into<String>) -> Result<()> {
        let req = MkdirReq { path: path.into() };
        self.request(Method::POST, "/fs/mkdir", Some(&req), false)
            .await
    }

    pub async fn rename(&self, req: RenameReq) -> Result<()> {
        self.request(Method::POST, "/fs/rename", Some(&req), false)
            .await
    }

    pub async fn batch_rename(&self, req: BatchRenameReq) -> Result<()> {
        self.request(Method::POST, "/fs/batch_rename", Some(&req), false)
            .await
    }

    pub async fn regex_rename(&self, req: RegexRenameReq) -> Result<()> {
        self.request(Method::POST, "/fs/regex_rename", Some(&req), false)
            .await
    }

    pub async fn move_items(&self, req: MoveCopyReq) -> Result<()> {
        self.request(Method::POST, "/fs/move", Some(&req), false)
            .await
    }

    pub async fn recursive_move(&self, req: RecursiveMoveReq) -> Result<()> {
        self.request(Method::POST, "/fs/recursive_move", Some(&req), false)
            .await
    }

    pub async fn copy_items(&self, req: MoveCopyReq) -> Result<Option<TasksResp>> {
        self.request(Method::POST, "/fs/copy", Some(&req), false)
            .await
    }

    pub async fn remove(&self, req: RemoveReq) -> Result<()> {
        self.request(Method::POST, "/fs/remove", Some(&req), false)
            .await
    }

    pub async fn remove_empty_directory(&self, src_dir: impl Into<String>) -> Result<()> {
        let req = RemoveEmptyDirectoryReq {
            src_dir: src_dir.into(),
        };
        self.request(
            Method::POST,
            "/fs/remove_empty_directory",
            Some(&req),
            false,
        )
        .await
    }

    pub async fn add_offline_download(&self, req: AddOfflineDownloadReq) -> Result<TasksResp> {
        self.request(Method::POST, "/fs/add_offline_download", Some(&req), false)
            .await
    }
}
