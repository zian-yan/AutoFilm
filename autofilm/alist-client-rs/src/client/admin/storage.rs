use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::{
        admin::{
            AdminPageQuery, IdQuery,
            storage::{Storage, StorageCreateResp, StorageReq},
        },
        common::PageResp,
    },
};

impl Client {
    pub async fn admin_storage_create(&self, req: StorageReq) -> Result<StorageCreateResp> {
        self.request(Method::POST, "/admin/storage/create", Some(&req), false)
            .await
    }

    pub async fn admin_storage_update(&self, req: StorageReq) -> Result<Option<StorageCreateResp>> {
        self.request(Method::POST, "/admin/storage/update", Some(&req), false)
            .await
    }

    pub async fn admin_storage_list(&self, query: AdminPageQuery) -> Result<PageResp<Storage>> {
        self.request_with_query(Method::GET, "/admin/storage/list", &query)
            .await
    }

    pub async fn admin_storage_enable(&self, id: u64) -> Result<()> {
        self.request_with_query(Method::POST, "/admin/storage/enable", &IdQuery { id })
            .await
    }

    pub async fn admin_storage_disable(&self, id: u64) -> Result<()> {
        self.request_with_query(Method::POST, "/admin/storage/disable", &IdQuery { id })
            .await
    }

    pub async fn admin_storage_get(&self, id: u64) -> Result<Storage> {
        self.request_with_query(Method::GET, "/admin/storage/get", &IdQuery { id })
            .await
    }

    pub async fn admin_storage_delete(&self, id: u64) -> Result<()> {
        self.request_with_query(Method::POST, "/admin/storage/delete", &IdQuery { id })
            .await
    }

    pub async fn admin_storage_load_all(&self) -> Result<()> {
        self.request_without_body(Method::POST, "/admin/storage/load_all")
            .await
    }
}
