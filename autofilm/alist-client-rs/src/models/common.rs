
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiResponse<T> {
    pub code: i32,
    pub message: String,
    pub data: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PageReq {
    pub page: i32,
    pub per_page: i32,
}

impl PageReq {
    pub fn all() -> Self {
        Self {
            page: 1,
            per_page: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageResp<T> {
    pub content: Vec<T>,
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    pub id: String,
    pub name: String,
    pub state: i32,
    pub status: String,
    pub progress: i32,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadResp {
    pub task: TaskInfo,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::auth::LoginResp;
    use serde_json::Value;

    #[test]
    fn api_response_deserializes_success_and_error_envelopes() {
        let ok: ApiResponse<LoginResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": { "token": "abc", "device_key": "dev" }
        }))
        .unwrap();
        assert_eq!(ok.data.token, "abc");
        assert_eq!(ok.data.device_key.as_deref(), Some("dev"));

        let err: ApiResponse<Value> = serde_json::from_value(serde_json::json!({
            "code": 403,
            "message": "permission denied",
            "data": null
        }))
        .unwrap();
        assert_eq!(err.code, 403);
        assert_eq!(err.message, "permission denied");
        assert!(err.data.is_null());
    }

    #[test]
    fn openapi_null_response_examples_match_envelope_model() {
        let success: ApiResponse<Option<Value>> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": null
        }))
        .unwrap();
        assert_eq!(success.code, 200);
        assert!(success.data.is_none());

        let forbidden: ApiResponse<Option<Value>> = serde_json::from_value(serde_json::json!({
            "code": 403,
            "message": "registration is disabled",
            "data": null
        }))
        .unwrap();
        assert_eq!(forbidden.code, 403);
        assert_eq!(forbidden.message, "registration is disabled");
        assert!(forbidden.data.is_none());
    }

    #[test]
    fn openapi_upload_task_examples_match_models() {
        let resp: ApiResponse<UploadResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "task": {
                    "id": "sdH2LbjyWRk",
                    "name": "upload animated_zoom.gif to [/data](/alist)",
                    "state": 0,
                    "status": "uploading",
                    "progress": 0,
                    "error": ""
                }
            }
        }))
        .unwrap();

        assert_eq!(resp.data.task.id, "sdH2LbjyWRk");
        assert_eq!(resp.data.task.status, "uploading");
        assert_eq!(resp.data.task.progress, 0);
    }
}
