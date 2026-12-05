
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadTaskInfo {
    pub id: String,
    pub name: String,
    pub state: String,
    pub status: String,
    pub progress: i32,
    pub error: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::ApiResponse;

    #[test]
    fn openapi_admin_upload_task_examples_match_models() {
        let resp: ApiResponse<Vec<UploadTaskInfo>> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": [{
                "id": "1",
                "name": "upload 1.png to [/s](/test)",
                "state": "succeeded",
                "status": "",
                "progress": 100,
                "error": ""
            }]
        }))
        .unwrap();

        assert_eq!(resp.data[0].id, "1");
        assert_eq!(resp.data[0].state, "succeeded");
        assert_eq!(resp.data[0].progress, 100);
    }
}
