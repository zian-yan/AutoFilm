
use super::ObjResp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveMetaReq {
    pub path: String,
    pub password: String,
    pub refresh: bool,
    pub archive_pass: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveContentResp {
    #[serde(flatten)]
    pub object: ObjResp,
    #[serde(default)]
    pub children: Vec<ArchiveContentResp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveMetaResp {
    pub comment: String,
    pub encrypted: bool,
    pub content: Vec<ArchiveContentResp>,
    #[serde(default)]
    pub sort: Option<Value>,
    #[serde(default)]
    pub raw_url: Option<String>,
    #[serde(default)]
    pub sign: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveListReq {
    pub path: String,
    pub password: String,
    pub refresh: bool,
    pub archive_pass: String,
    pub page: i32,
    pub per_page: i32,
    pub inner_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveListResp {
    pub content: Vec<ObjResp>,
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveDecompressReq {
    pub src_dir: String,
    pub dst_dir: String,
    pub name: Vec<String>,
    pub archive_pass: String,
    pub inner_path: String,
    pub cache_full: bool,
    pub put_into_new_dir: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::ApiResponse;
    use crate::models::fs::tests::object_with;
    use serde_json::{Map, Value};

    #[test]
    fn archive_meta_resp_deserializes_recursive_tree() {
        let child = object_with(Map::from_iter([(
            "children".to_string(),
            Value::Array(Vec::new()),
        )]));
        let root = object_with(Map::from_iter([(
            "children".to_string(),
            Value::Array(vec![child]),
        )]));
        let resp: ApiResponse<ArchiveMetaResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "comment": "archive comment",
                "encrypted": false,
                "content": [root],
                "sort": { "order_by": "name" },
                "raw_url": "https://example.test/ad/demo.zip",
                "sign": "archive-sign"
            }
        }))
        .unwrap();

        assert_eq!(resp.data.comment, "archive comment");
        assert_eq!(resp.data.content[0].children.len(), 1);
        assert_eq!(resp.data.sign.as_deref(), Some("archive-sign"));
    }
}
