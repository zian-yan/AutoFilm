use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::fs::archive::{
        ArchiveDecompressReq, ArchiveListReq, ArchiveListResp, ArchiveMetaReq, ArchiveMetaResp,
    },
};

impl Client {
    pub async fn archive_meta(&self, req: ArchiveMetaReq) -> Result<ArchiveMetaResp> {
        self.request(Method::POST, "/fs/archive/meta", Some(&req), false)
            .await
    }

    pub async fn archive_list(&self, req: ArchiveListReq) -> Result<ArchiveListResp> {
        self.request(Method::POST, "/fs/archive/list", Some(&req), false)
            .await
    }

    pub async fn archive_decompress(&self, req: ArchiveDecompressReq) -> Result<()> {
        self.request(Method::POST, "/fs/archive/decompress", Some(&req), false)
            .await
    }
}
