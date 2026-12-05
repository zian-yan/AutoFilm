use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::{
        admin::{
            AdminPageQuery, IdQuery,
            label::{Label, LabelCreateReq, LabelDeleteReq, LabelIdResp, LabelUpdateReq},
        },
        common::PageResp,
    },
};

impl Client {
    pub async fn admin_label_list(&self, query: AdminPageQuery) -> Result<PageResp<Label>> {
        self.request_with_query(Method::GET, "/admin/label/list", &query)
            .await
    }

    pub async fn admin_label_create(&self, req: LabelCreateReq) -> Result<LabelIdResp> {
        self.request(Method::POST, "/admin/label/create", Some(&req), false)
            .await
    }

    pub async fn admin_label_update(&self, req: LabelUpdateReq) -> Result<Label> {
        self.request(Method::POST, "/admin/label/update", Some(&req), false)
            .await
    }

    pub async fn admin_label_get(&self, id: u64) -> Result<Label> {
        self.request_with_query(Method::GET, "/admin/label/get", &IdQuery { id })
            .await
    }

    pub async fn admin_label_delete(&self, id: impl Into<String>) -> Result<()> {
        let req = LabelDeleteReq { id: id.into() };
        self.request(Method::POST, "/admin/label/delete", Some(&req), false)
            .await
    }
}
