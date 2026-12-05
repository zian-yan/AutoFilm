
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginReq {
    pub username: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otp_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginResp {
    pub token: String,
    #[serde(default)]
    pub device_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterReq {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verify2FaReq {
    pub code: String,
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generate2FaResp {
    pub qr: String,
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionEntry {
    pub path: String,
    pub permission: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserResp {
    pub id: u64,
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    pub base_path: String,
    #[serde(deserialize_with = "deserialize_role_ids")]
    pub role: Vec<i32>,
    pub disabled: bool,
    pub permission: i32,
    #[serde(default)]
    pub sso_id: Option<String>,
    pub otp: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub role_names: Vec<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub permissions: Vec<PermissionEntry>,
}

pub type MeResp = UserResp;

fn deserialize_role_ids<'de, D>(deserializer: D) -> Result<Vec<i32>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RoleIds {
        Many(Vec<i32>),
        One(i32),
    }

    match RoleIds::deserialize(deserializer)? {
        RoleIds::Many(values) => Ok(values),
        RoleIds::One(value) => Ok(vec![value]),
    }
}

fn null_to_default<'a, D, T: Default + DeserializeOwned>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'a>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::common::ApiResponse;

    #[test]
    fn openapi_login_examples_match_models() {
        let req = LoginReq {
            username: "{{alist_username}}".to_string(),
            password: "{{alist_password}}".to_string(),
            otp_code: None,
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "username": "{{alist_username}}",
                "password": "{{alist_password}}"
            })
        );

        let resp: ApiResponse<LoginResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": { "token": "abcd" }
        }))
        .unwrap();
        assert_eq!(resp.data.token, "abcd");
        assert_eq!(resp.data.device_key, None);
    }

    #[test]
    fn openapi_register_example_matches_model() {
        let req = RegisterReq {
            username: "string".to_string(),
            password: "string".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::json!({
                "username": "string",
                "password": "string"
            })
        );
    }

    #[test]
    fn openapi_two_factor_examples_match_models() {
        let generated: ApiResponse<Generate2FaResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "qr": "data:image/png;base64,iVBORw0KGgoAAAANSUhE",
                "secret": "RPQZG4MDS3"
            }
        }))
        .unwrap();
        assert_eq!(generated.data.secret, "RPQZG4MDS3");

        let verify = Verify2FaReq {
            code: "123456".to_string(),
            secret: generated.data.secret,
        };
        assert_eq!(
            serde_json::to_value(&verify).unwrap(),
            serde_json::json!({
                "code": "123456",
                "secret": "RPQZG4MDS3"
            })
        );
    }

    #[test]
    fn openapi_me_example_matches_model() {
        let resp: ApiResponse<MeResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "id": 2,
                "username": "admin",
                "password": "",
                "base_path": "/",
                "role": [2],
                "disabled": false,
                "permission": 65535,
                "sso_id": "",
                "otp": false,
                "role_names": ["admin"],
                "permissions": [{ "path": "/", "permission": 65535 }]
            }
        }))
        .unwrap();

        assert_eq!(resp.data.id, 2);
        assert_eq!(resp.data.username, "admin");
        assert_eq!(resp.data.password.as_deref(), Some(""));
        assert_eq!(resp.data.role, vec![2]);
        assert_eq!(resp.data.role_names, vec!["admin"]);
        assert_eq!(resp.data.permissions[0].permission, 65535);
    }

    #[test]
    fn me_role_accepts_legacy_single_integer() {
        let resp: ApiResponse<MeResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "id": 2,
                "username": "admin",
                "password": "",
                "base_path": "/",
                "role": 2,
                "disabled": false,
                "permission": 65535,
                "sso_id": "",
                "otp": false,
                "role_names": ["admin"],
                "permissions": [{ "path": "/", "permission": 65535 }]
            }
        }))
        .unwrap();

        assert_eq!(resp.data.role, vec![2]);
    }

    #[test]
    fn me_accepts_null_role_names_and_permissions_from_deployed_server() {
        let resp: ApiResponse<MeResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "id": 1,
                "username": "akimio",
                "password": "",
                "base_path": "/",
                "role": [2],
                "disabled": false,
                "permission": 65535,
                "sso_id": "",
                "otp": false,
                "role_names": null,
                "permissions": null
            }
        }))
        .unwrap();

        assert_eq!(resp.code, 200);
        assert_eq!(resp.message, "success");

        assert_eq!(resp.data.id, 1);
        assert_eq!(resp.data.username, "akimio");
        assert_eq!(resp.data.password.as_deref(), Some(""));
        assert_eq!(resp.data.base_path, "/");
        assert_eq!(resp.data.role, vec![2]);
        assert!(!resp.data.disabled);
        assert_eq!(resp.data.permission, 65535);
        assert_eq!(resp.data.sso_id.as_deref(), Some(""));
        assert!(!resp.data.otp);

        assert!(resp.data.role_names.is_empty());
        assert!(resp.data.permissions.is_empty());
    }

    #[test]
    fn me_accepts_missing_role_names_and_permissions() {
        let resp: ApiResponse<MeResp> = serde_json::from_value(serde_json::json!({
            "code": 200,
            "message": "success",
            "data": {
                "id": 1,
                "username": "akimio",
                "password": "",
                "base_path": "/",
                "role": [2],
                "disabled": false,
                "permission": 65535,
                "sso_id": "",
                "otp": false
            }
        }))
        .unwrap();

        assert_eq!(resp.data.role, vec![2]);
        assert!(resp.data.role_names.is_empty());
        assert!(resp.data.permissions.is_empty());
    }
}
