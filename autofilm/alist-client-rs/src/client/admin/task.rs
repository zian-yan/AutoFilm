
use super::super::Client;
use crate::error::Result;
use crate::models::admin::TaskIdQuery;
use crate::models::admin::task::UploadTaskInfo;
use reqwest::Method;

impl Client {
    pub async fn admin_upload_task_info(
        &self,
        tid: impl Into<String>,
    ) -> Result<Vec<UploadTaskInfo>> {
        let query = TaskIdQuery { tid: tid.into() };
        self.request_with_query(Method::POST, "/admin/task/upload/info", &query)
            .await
    }

    pub async fn admin_upload_task_done(&self) -> Result<Vec<UploadTaskInfo>> {
        self.request_without_body(Method::GET, "/admin/task/upload/done")
            .await
    }

    pub async fn admin_upload_task_undone(&self) -> Result<Vec<UploadTaskInfo>> {
        self.request_without_body(Method::GET, "/admin/task/upload/undone")
            .await
    }

    pub async fn admin_upload_task_delete(&self, tid: impl Into<String>) -> Result<()> {
        let query = TaskIdQuery { tid: tid.into() };
        self.request_with_query(Method::POST, "/admin/task/upload/delete", &query)
            .await
    }

    pub async fn admin_upload_task_cancel(&self, tid: impl Into<String>) -> Result<()> {
        let query = TaskIdQuery { tid: tid.into() };
        self.request_with_query(Method::POST, "/admin/task/upload/cancel", &query)
            .await
    }

    pub async fn admin_upload_task_retry(&self, tid: impl Into<String>) -> Result<()> {
        let query = TaskIdQuery { tid: tid.into() };
        self.request_with_query(Method::POST, "/admin/task/upload/retry", &query)
            .await
    }

    pub async fn admin_upload_task_clear_done(&self) -> Result<()> {
        self.request_without_body(Method::POST, "/admin/task/upload/clear_done")
            .await
    }

    pub async fn admin_upload_task_clear_succeeded(&self) -> Result<()> {
        self.request_without_body(Method::POST, "/admin/task/upload/clear_succeeded")
            .await
    }
}
