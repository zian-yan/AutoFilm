pub mod archive;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::models::common::TaskInfo;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjResp {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub virtual_path: Option<String>,
    pub name: String,
    pub size: i64,
    pub is_dir: bool,
    pub modified: DateTime<Utc>,
    pub created: DateTime<Utc>,
    pub sign: String,
    pub thumb: String,
    #[serde(rename = "type")]
    pub obj_type: i32,
    pub hashinfo: String,
    #[serde(default)]
    pub hash_info: Option<Value>,
    #[serde(default)]
    pub storage_class: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelResp {
    pub id: u64,
    #[serde(default)]
    pub r#type: Option<i32>,
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjLabelResp {
    #[serde(flatten)]
    pub object: ObjResp,
    #[serde(default)]
    pub label_list: Option<Vec<LabelResp>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsListReq {
    pub path: String,
    pub password: String,
    pub refresh: bool,
    pub page: i32,
    pub per_page: i32,
}

impl FsListReq {
    pub fn all(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            password: String::new(),
            refresh: false,
            page: 1,
            per_page: 0,
        }
    }

    pub fn all_refreshed(path: impl Into<String>) -> Self {
        Self {
            refresh: true,
            ..Self::all(path)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsListResp {
    pub content: Vec<ObjLabelResp>,
    pub total: i64,
    #[serde(default)]
    pub filtered_total: Option<i64>,
    #[serde(default)]
    pub page: Option<i32>,
    #[serde(default)]
    pub per_page: Option<i32>,
    #[serde(default)]
    pub has_more: Option<bool>,
    #[serde(default)]
    pub pages_total: Option<i32>,
    pub readme: String,
    pub header: String,
    pub write: bool,
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsGetReq {
    pub path: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FsGetResp {
    #[serde(flatten)]
    pub object: ObjResp,
    pub raw_url: String,
    pub readme: String,
    #[serde(default)]
    pub header: Option<String>,
    pub provider: String,
    #[serde(default)]
    pub related: Option<Vec<ObjResp>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirsReq {
    pub path: String,
    pub password: String,
    pub force_root: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirResp {
    pub name: String,
    pub modified: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MkdirReq {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveCopyReq {
    pub src_dir: String,
    pub dst_dir: String,
    pub names: Vec<String>,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameReq {
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchRenameObject {
    pub src_name: String,
    pub new_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchRenameReq {
    pub src_dir: String,
    pub rename_objects: Vec<BatchRenameObject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegexRenameReq {
    pub src_dir: String,
    pub src_name_regex: String,
    pub new_name_regex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecursiveMoveReq {
    pub src_dir: String,
    pub dst_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddOfflineDownloadReq {
    pub urls: Vec<String>,
    pub path: String,
    pub tool: String,
    pub delete_policy: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveReq {
    pub dir: String,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveEmptyDirectoryReq {
    pub src_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchReq {
    pub parent: String,
    pub keywords: String,
    pub scope: i32,
    pub page: i32,
    pub per_page: i32,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResp {
    pub parent: String,
    pub name: String,
    pub is_dir: bool,
    pub size: i64,
    #[serde(rename = "type")]
    pub obj_type: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TasksResp {
    pub tasks: Vec<TaskInfo>,
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::{Map, Value};

    use super::*;
    use crate::models::common::{ApiResponse, PageResp};

    pub(crate) fn object_json() -> Value {
        serde_json::json!({
            "id": "obj-id",
            "path": "/movies/demo.mkv",
            "virtual_path": "/demo.mkv",
            "name": "demo.mkv",
            "size": 393090,
            "is_dir": false,
            "modified": "2023-07-19T09:48:13.695585868+08:00",
            "created": "2023-07-19T09:48:13.695585868+08:00",
            "sign": "signed",
            "thumb": "thumb",
            "type": 2,
            "hashinfo": "md5:abc",
            "hash_info": { "md5": "abc" },
            "storage_class": "STANDARD"
        })
    }

    pub(crate) fn object_with(mut extra: Map<String, Value>) -> Value {
        let mut object = object_json().as_object().unwrap().clone();
        object.append(&mut extra);
        Value::Object(object)
    }

    #[test]
    fn obj_resp_deserializes_current_fs_shape() {
        let obj: ObjResp = serde_json::from_value(object_json()).unwrap();
        assert_eq!(obj.name, "demo.mkv");
        assert_eq!(obj.obj_type, 2);
        assert_eq!(obj.storage_class.as_deref(), Some("STANDARD"));
        assert!(obj.hash_info.is_some());
    }

    #[test]
    fn fs_list_all_refreshed_sets_refresh_flag() {
        let cached = FsListReq::all("/media");
        assert!(!cached.refresh);
        assert_eq!(cached.page, 1);
        assert_eq!(cached.per_page, 0);

        let fresh = FsListReq::all_refreshed("/media");
        assert!(fresh.refresh);
        assert_eq!(
            serde_json::to_value(&fresh).unwrap(),
            serde_json::json!({
                "path": "/media",
                "password": "",
                "refresh": true,
                "page": 1,
                "per_page": 0
            })
        );
    }

    #[test]
    fn fs_list_resp_matches_current_api_shape() {
        let item = object_with(Map::from_iter([("label_list".to_string(), Value::Null)]));
        let resp: ApiResponse<FsListResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "content": [item],
                "total": 1,
                "filtered_total": 1,
                "page": 1,
                "per_page": 0,
                "has_more": false,
                "pages_total": 1,
                "readme": "",
                "header": "",
                "write": true,
                "provider": "Local"
            }
        }))
        .unwrap();

        assert_eq!(resp.data.content.len(), 1);
        assert_eq!(resp.data.filtered_total, Some(1));
        assert_eq!(resp.data.page, Some(1));
        assert_eq!(resp.data.per_page, Some(0));
        assert_eq!(resp.data.has_more, Some(false));
        assert_eq!(resp.data.pages_total, Some(1));
        assert_eq!(resp.data.provider, "Local");
        assert!(resp.data.write);
    }

    #[test]
    fn fs_list_resp_accepts_legacy_api_shape_without_pagination_metadata() {
        let item = object_with(Map::new());
        let resp: ApiResponse<FsListResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "content": [item],
                "total": 1,
                "readme": "",
                "header": "",
                "write": true,
                "provider": "ANiOpen"
            }
        }))
        .unwrap();

        assert_eq!(resp.data.content.len(), 1);
        assert_eq!(resp.data.total, 1);
        assert_eq!(resp.data.filtered_total, None);
        assert_eq!(resp.data.page, None);
        assert_eq!(resp.data.per_page, None);
        assert_eq!(resp.data.has_more, None);
        assert_eq!(resp.data.pages_total, None);
        assert_eq!(resp.data.provider, "ANiOpen");
    }

    #[test]
    fn openapi_fs_get_examples_match_models() {
        let req = FsGetReq {
            path: "/t".to_string(),
            password: String::new(),
            page: Some(1),
            per_page: Some(0),
            refresh: Some(false),
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "path": "/t",
                "password": "",
                "page": 1,
                "per_page": 0,
                "refresh": false
            })
        );

        let resp: ApiResponse<FsGetResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "name": "Alist V3.md",
                "size": 2618,
                "is_dir": false,
                "modified": "2024-05-17T16:05:36.4651534+08:00",
                "created": "2024-05-17T16:05:29.2001008+08:00",
                "sign": "",
                "thumb": "",
                "type": 4,
                "hashinfo": "null",
                "hash_info": null,
                "raw_url": "http://127.0.0.1:5244/p/local/Alist%20V3.md",
                "readme": "",
                "header": "",
                "provider": "Local",
                "related": null
            }
        }))
        .unwrap();

        assert_eq!(resp.data.object.name, "Alist V3.md");
        assert_eq!(resp.data.object.obj_type, 4);
        assert_eq!(
            resp.data.raw_url,
            "http://127.0.0.1:5244/p/local/Alist%20V3.md"
        );
        assert_eq!(resp.data.related, None);
    }

    #[test]
    fn openapi_dirs_examples_match_models() {
        let req = DirsReq {
            path: "/t".to_string(),
            password: String::new(),
            force_root: false,
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "path": "/t",
                "password": "",
                "force_root": false
            })
        );

        let resp: ApiResponse<Vec<DirResp>> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": [{
                "name": "a",
                "modified": "2023-07-19T09:48:13.695585868+08:00"
            }]
        }))
        .unwrap();

        assert_eq!(resp.data.len(), 1);
        assert_eq!(resp.data[0].name, "a");
    }

    #[test]
    fn openapi_search_examples_match_models() {
        let req = SearchReq {
            parent: "/local".to_string(),
            keywords: "test".to_string(),
            scope: 0,
            page: 1,
            per_page: 1,
            password: String::new(),
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "parent": "/local",
                "keywords": "test",
                "scope": 0,
                "page": 1,
                "per_page": 1,
                "password": ""
            })
        );

        let resp: ApiResponse<PageResp<SearchResp>> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "content": [{
                    "parent": "/m",
                    "name": "4305da1e",
                    "is_dir": false,
                    "size": 393090,
                    "type": 0
                }],
                "total": 1
            }
        }))
        .unwrap();

        assert_eq!(resp.data.total, 1);
        assert_eq!(resp.data.content[0].name, "4305da1e");
        assert_eq!(resp.data.content[0].obj_type, 0);
    }

    #[test]
    fn openapi_mutation_request_examples_match_models() {
        let mkdir = MkdirReq {
            path: "/tt".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&mkdir).unwrap(),
            serde_json::json!({ "path": "/tt" })
        );

        let rename = RenameReq {
            name: "test3".to_string(),
            path: "/阿里云盘/test2".to_string(),
            overwrite: false,
        };
        assert_eq!(
            serde_json::to_value(&rename).unwrap(),
            serde_json::json!({
                "path": "/阿里云盘/test2",
                "name": "test3",
                "overwrite": false
            })
        );

        let batch = BatchRenameReq {
            src_dir: "/m2".to_string(),
            rename_objects: vec![BatchRenameObject {
                src_name: "test.txt".to_string(),
                new_name: "aaas2.txt".to_string(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&batch).unwrap(),
            serde_json::json!({
                "src_dir": "/m2",
                "rename_objects": [{
                    "src_name": "test.txt",
                    "new_name": "aaas2.txt"
                }]
            })
        );

        let regex = RegexRenameReq {
            src_dir: "/m2".to_string(),
            src_name_regex: "(.*)\\.txt".to_string(),
            new_name_regex: "$1.md".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&regex).unwrap(),
            serde_json::json!({
                "src_dir": "/m2",
                "src_name_regex": "(.*)\\.txt",
                "new_name_regex": "$1.md"
            })
        );

        let recursive = RecursiveMoveReq {
            src_dir: "/source".to_string(),
            dst_dir: "/dest".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&recursive).unwrap(),
            serde_json::json!({
                "src_dir": "/source",
                "dst_dir": "/dest"
            })
        );
    }

    #[test]
    fn openapi_offline_download_task_example_matches_model() {
        let req = AddOfflineDownloadReq {
            path: "/local".to_string(),
            urls: vec![
                "https://www.baidu.com/img/PCtm_d9c8750bed0b3c7d089fa7d55720d6cf.png".to_string(),
            ],
            tool: "SimpleHttp".to_string(),
            delete_policy: "delete_on_upload_succeed".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "urls": ["https://www.baidu.com/img/PCtm_d9c8750bed0b3c7d089fa7d55720d6cf.png"],
                "path": "/local",
                "tool": "SimpleHttp",
                "delete_policy": "delete_on_upload_succeed"
            })
        );

        let resp: ApiResponse<TasksResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "tasks": [{
                    "id": "jwy7BrfZRzbI2xWg7-y",
                    "name": "download https://www.baidu.com/img/20d6cf.png to (/local)",
                    "state": 0,
                    "status": "",
                    "progress": 0,
                    "error": ""
                }]
            }
        }))
        .unwrap();

        assert_eq!(resp.data.tasks.len(), 1);
        assert_eq!(resp.data.tasks[0].id, "jwy7BrfZRzbI2xWg7-y");
    }
}
