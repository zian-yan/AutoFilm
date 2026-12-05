use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::{
        admin::{
            IdQuery, UsernameQuery,
            user::{AdminUser, AdminUserReq},
        },
        common::PageResp,
    },
};

impl Client {
    pub async fn admin_user_list(&self) -> Result<PageResp<AdminUser>> {
        self.request_without_body(Method::GET, "/admin/user/list")
            .await
    }

    pub async fn admin_user_get(&self, id: u64) -> Result<AdminUser> {
        self.request_with_query(Method::GET, "/admin/user/get", &IdQuery { id })
            .await
    }

    pub async fn admin_user_create(&self, req: AdminUserReq) -> Result<()> {
        self.request(Method::POST, "/admin/user/create", Some(&req), false)
            .await
    }

    pub async fn admin_user_update(&self, req: AdminUserReq) -> Result<()> {
        self.request(Method::POST, "/admin/user/update", Some(&req), false)
            .await
    }

    pub async fn admin_user_cancel_2fa(&self, id: u64) -> Result<()> {
        self.request_with_query(Method::POST, "/admin/user/cancel_2fa", &IdQuery { id })
            .await
    }

    pub async fn admin_user_delete(&self, id: u64) -> Result<()> {
        self.request_with_query(Method::POST, "/admin/user/delete", &IdQuery { id })
            .await
    }

    pub async fn admin_user_delete_cache(&self, username: impl Into<String>) -> Result<()> {
        let query = UsernameQuery {
            username: username.into(),
        };
        self.request_with_query(Method::POST, "/admin/user/del_cache", &query)
            .await
    }
}
