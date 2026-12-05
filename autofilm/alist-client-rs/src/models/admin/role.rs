
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolePermissionEntry {
    pub path: String,
    pub permission: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub permission_scopes: Vec<RolePermissionEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_permission: Option<String>,
}

pub type RoleReq = Role;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::{ApiResponse, PageResp};

    fn role_json() -> serde_json::Value {
        serde_json::json!({
            "id": 1,
            "name": "guest",
            "description": "Guest",
            "permission_scopes": [{ "path": "/", "permission": 0 }]
        })
    }

    #[test]
    fn openapi_admin_role_examples_match_models() {
        let list: ApiResponse<PageResp<Role>> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "content": [role_json()],
                "total": 1
            }
        }))
        .unwrap();
        assert_eq!(list.data.content[0].name, "guest");

        let req = RoleReq {
            id: 1,
            name: "admin".to_string(),
            description: "Administrator role".to_string(),
            permission_scopes: vec![RolePermissionEntry {
                path: "/admin".to_string(),
                permission: 7,
            }],
            raw_permission: Some(r#"[{"path":"/admin","permission":7}]"#.to_string()),
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "id": 1,
                "name": "admin",
                "description": "Administrator role",
                "permission_scopes": [{ "path": "/admin", "permission": 7 }],
                "raw_permission": "[{\"path\":\"/admin\",\"permission\":7}]"
            })
        );
    }
}
