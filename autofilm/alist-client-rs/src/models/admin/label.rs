
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: u64,
    #[serde(rename = "type")]
    pub label_type: i32,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub bg_color: Option<String>,
    #[serde(default)]
    pub create_time: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelCreateReq {
    pub name: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub label_type: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelUpdateReq {
    pub id: u64,
    pub name: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub label_type: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub bg_color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelDeleteReq {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelIdResp {
    pub id: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::{ApiResponse, PageResp};

    fn label_json() -> serde_json::Value {
        serde_json::json!({
            "id": 0,
            "type": 0,
            "name": "string",
            "description": "string",
            "bg_color": "string",
            "create_time": "string"
        })
    }

    #[test]
    fn openapi_admin_label_examples_match_models() {
        let list: ApiResponse<PageResp<Label>> = serde_json::from_value(serde_json::json!({
            "code": 0,
            "message": "string",
            "data": {
                "content": [label_json()],
                "total": 0
            }
        }))
        .unwrap();
        assert_eq!(list.data.content[0].name, "string");

        let create = LabelCreateReq {
            name: "string".to_string(),
            label_type: Some(serde_json::json!(0)),
            description: Some("string".to_string()),
            bg_color: Some("string".to_string()),
        };
        assert_eq!(
            serde_json::to_value(&create).unwrap(),
            serde_json::json!({
                "name": "string",
                "type": 0,
                "description": "string",
                "bg_color": "string"
            })
        );

        let id: ApiResponse<LabelIdResp> = serde_json::from_value(serde_json::json!({
            "code": 0,
            "message": "string",
            "data": { "id": 0 }
        }))
        .unwrap();
        assert_eq!(id.data.id, 0);
    }
}
