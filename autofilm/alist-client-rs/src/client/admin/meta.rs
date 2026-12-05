use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::{
        admin::{
            AdminPageQuery, IdQuery,
            meta::{Meta, MetaReq},
        },
        common::PageResp,
    },
};

impl Client {
    pub async fn admin_meta_list(&self, query: AdminPageQuery) -> Result<PageResp<Meta>> {
        self.request_with_query(Method::GET, "/admin/meta/list", &query)
            .await
    }

    pub async fn admin_meta_get(&self, id: u64) -> Result<Meta> {
        self.request_with_query(Method::GET, "/admin/meta/get", &IdQuery { id })
            .await
    }

    pub async fn admin_meta_create(&self, req: MetaReq) -> Result<()> {
        self.request(Method::POST, "/admin/meta/create", Some(&req), false)
            .await
    }

    pub async fn admin_meta_update(&self, req: MetaReq) -> Result<()> {
        self.request(Method::POST, "/admin/meta/update", Some(&req), false)
            .await
    }

    pub async fn admin_meta_delete(&self, id: u64) -> Result<()> {
        self.request_with_query(Method::POST, "/admin/meta/delete", &IdQuery { id })
            .await
    }
}
