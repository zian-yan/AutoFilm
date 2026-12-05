
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub value: String,
    pub help: String,
    #[serde(rename = "type")]
    pub value_type: String,
    pub options: String,
    pub group: i32,
    pub flag: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SettingListQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SettingGetQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingKeyQuery {
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAria2Req {
    pub uri: String,
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetQbitReq {
    pub url: String,
    pub seedtime: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::ApiResponse;

    fn setting_json() -> serde_json::Value {
        serde_json::json!({
            "key": "aria2_uri",
            "value": "http://localhost:6800/jsonrpc",
            "help": "",
            "type": "string",
            "options": "",
            "group": 5,
            "flag": 1
        })
    }

    #[test]
    fn openapi_admin_setting_examples_match_models() {
        let list: ApiResponse<Vec<Setting>> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": [setting_json()]
        }))
        .unwrap();
        assert_eq!(list.data[0].key, "aria2_uri");
        assert_eq!(list.data[0].value_type, "string");

        let one: ApiResponse<Setting> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": setting_json()
        }))
        .unwrap();
        assert_eq!(one.data.group, 5);

        let aria2 = SetAria2Req {
            uri: "string".to_string(),
            secret: "string".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&aria2).unwrap(),
            serde_json::json!({ "uri": "string", "secret": "string" })
        );

        let qbit = SetQbitReq {
            url: "string".to_string(),
            seedtime: "string".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&qbit).unwrap(),
            serde_json::json!({ "url": "string", "seedtime": "string" })
        );
    }
}
