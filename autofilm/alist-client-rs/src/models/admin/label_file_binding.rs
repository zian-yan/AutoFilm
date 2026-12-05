use serde::{Deserialize, Serialize};

use crate::models::admin::label::Label;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelFileBindingCreateReq {
    pub label_ids: String,
    pub name: String,
    pub id: String,
    pub path: String,
    pub size: i64,
    pub is_dir: bool,
    pub modified: String,
    pub created: String,
    pub sign: String,
    pub thumb: String,
    #[serde(rename = "type")]
    pub obj_type: i32,
    pub hashinfo: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelFileBindingCreateResp {
    pub msg: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelFileBindingDeleteReq {
    pub label_id: String,
    pub file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabeledFile {
    pub id: String,
    pub path: String,
    pub name: String,
    pub size: i64,
    pub is_dir: bool,
    pub modified: String,
    pub created: String,
    pub sign: String,
    pub thumb: String,
    #[serde(rename = "type")]
    pub obj_type: i32,
    pub hashinfo: String,
    pub label_list: Vec<Label>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelFileBindingBatchReq {
    pub items: Vec<LabelFileBindingBatchItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelFileBindingBatchItem {
    pub path: String,
    pub name: String,
    #[serde(rename = "isDir")]
    pub is_dir: bool,
    #[serde(rename = "labelIdList")]
    pub label_id_list: Vec<u64>,
    pub size: i64,
    #[serde(rename = "type")]
    pub obj_type: i32,
    pub modified: String,
    pub created: String,
    pub sign: String,
    pub thumb: String,
    #[serde(rename = "hashInfoStr")]
    pub hash_info_str: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelFileBindingBatchResp {
    pub failed: i64,
    pub results: Vec<LabelFileBindingBatchResult>,
    pub succeed: i64,
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelFileBindingBatchResult {
    pub name: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileNameQuery {
    pub file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelIdQuery {
    pub label_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::ApiResponse;

    #[test]
    fn openapi_admin_label_file_binding_examples_match_models() {
        let create = LabelFileBindingCreateReq {
            label_ids: "string".to_string(),
            name: "string".to_string(),
            id: "string".to_string(),
            path: "string".to_string(),
            size: 0,
            is_dir: true,
            modified: "string".to_string(),
            created: "string".to_string(),
            sign: "string".to_string(),
            thumb: "string".to_string(),
            obj_type: 0,
            hashinfo: "string".to_string(),
        };
        assert_eq!(serde_json::to_value(&create).unwrap()["type"], 0);

        let labels: ApiResponse<Vec<Label>> = serde_json::from_value(serde_json::json!({
            "code": 0,
            "message": "string",
            "data": [{
                "id": 0,
                "type": 0,
                "name": "string",
                "create_time": "string"
            }]
        }))
        .unwrap();
        assert_eq!(labels.data[0].name, "string");

        let batch: ApiResponse<LabelFileBindingBatchResp> =
            serde_json::from_value(serde_json::json!({
                "code": 200,
                "message": "success",
                "data": {
                    "failed": 0,
                    "results": [{ "name": "20221226_210943.jpg", "ok": true }],
                    "succeed": 1,
                    "total": 1
                }
            }))
            .unwrap();
        assert!(batch.data.results[0].ok);
    }
}
