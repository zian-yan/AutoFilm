use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::{
        admin::{
            IdQuery,
            role::{Role, RoleReq},
        },
        common::PageResp,
    },
};

impl Client {
    pub async fn admin_role_list(&self) -> Result<PageResp<Role>> {
        self.request_without_body(Method::GET, "/admin/role/list")
            .await
    }

    pub async fn admin_role_get(&self, id: u64) -> Result<Role> {
        self.request_with_query(Method::GET, "/admin/role/get", &IdQuery { id })
            .await
    }

    pub async fn admin_role_create(&self, req: RoleReq) -> Result<()> {
        self.request(Method::POST, "/admin/role/create", Some(&req), false)
            .await
    }

    pub async fn admin_role_update(&self, req: RoleReq) -> Result<()> {
        self.request(Method::POST, "/admin/role/update", Some(&req), false)
            .await
    }

    pub async fn admin_role_delete(&self, id: u64) -> Result<()> {
        self.request_with_query(Method::POST, "/admin/role/delete", &IdQuery { id })
            .await
    }
}
