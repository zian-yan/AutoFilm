use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::admin::{
        label::Label,
        label_file_binding::{
            FileNameQuery, LabelFileBindingBatchReq, LabelFileBindingBatchResp,
            LabelFileBindingCreateReq, LabelFileBindingCreateResp, LabelFileBindingDeleteReq,
            LabelIdQuery, LabeledFile,
        },
    },
};

impl Client {
    pub async fn admin_label_file_binding_create(
        &self,
        req: LabelFileBindingCreateReq,
    ) -> Result<LabelFileBindingCreateResp> {
        self.request(
            Method::POST,
            "/admin/label_file_binding/create",
            Some(&req),
            false,
        )
        .await
    }

    pub async fn admin_label_file_binding_get(
        &self,
        file_name: impl Into<String>,
    ) -> Result<Vec<Label>> {
        let query = FileNameQuery {
            file_name: file_name.into(),
        };
        self.request_with_query(Method::GET, "/admin/label_file_binding/get", &query)
            .await
    }

    pub async fn admin_label_file_binding_delete(
        &self,
        req: LabelFileBindingDeleteReq,
    ) -> Result<()> {
        self.request(
            Method::POST,
            "/admin/label_file_binding/delete",
            Some(&req),
            false,
        )
        .await
    }

    pub async fn admin_label_file_binding_get_file_by_label(
        &self,
        label_id: impl Into<String>,
    ) -> Result<Vec<LabeledFile>> {
        let query = LabelIdQuery {
            label_id: label_id.into(),
        };
        self.request_with_query(
            Method::GET,
            "/admin/label_file_binding/get_file_by_label",
            &query,
        )
        .await
    }

    pub async fn admin_label_file_binding_create_batch(
        &self,
        req: LabelFileBindingBatchReq,
    ) -> Result<LabelFileBindingBatchResp> {
        self.request(
            Method::POST,
            "/admin/label_file_binding/create_batch",
            Some(&req),
            false,
        )
        .await
    }
}
