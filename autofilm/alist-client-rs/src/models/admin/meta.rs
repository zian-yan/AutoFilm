
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub id: u64,
    pub path: String,
    pub password: String,
    pub p_sub: bool,
    pub write: bool,
    pub w_sub: bool,
    pub hide: String,
    pub h_sub: bool,
    pub readme: String,
    pub r_sub: bool,
}

pub type MetaReq = Meta;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::{ApiResponse, PageResp};

    fn meta_json() -> serde_json::Value {
        serde_json::json!({
            "id": 1,
            "path": "/a",
            "password": "c",
            "p_sub": false,
            "write": false,
            "w_sub": false,
            "hide": "",
            "h_sub": false,
            "readme": "",
            "r_sub": false
        })
    }

    #[test]
    fn openapi_admin_meta_examples_match_models() {
        let meta: Meta = serde_json::from_value(meta_json()).unwrap();
        assert_eq!(meta.id, 1);
        assert_eq!(meta.path, "/a");

        let req = MetaReq {
            id: 0,
            path: "/a".to_string(),
            password: "c".to_string(),
            p_sub: false,
            write: false,
            w_sub: false,
            hide: String::new(),
            h_sub: false,
            readme: String::new(),
            r_sub: false,
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "id": 0,
                "path": "/a",
                "password": "c",
                "p_sub": false,
                "write": false,
                "w_sub": false,
                "hide": "",
                "h_sub": false,
                "readme": "",
                "r_sub": false
            })
        );

        let list: ApiResponse<PageResp<Meta>> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "content": [meta_json()],
                "total": 1
            }
        }))
        .unwrap();
        assert_eq!(list.data.total, 1);
        assert_eq!(list.data.content[0].password, "c");
    }
}
