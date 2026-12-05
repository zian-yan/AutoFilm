use reqwest::Method;

use super::super::Client;
use crate::{
    error::Result,
    models::admin::{
        DriverQuery,
        driver::{DriverInfoResp, DriverListResp, DriverNamesResp},
    },
};

impl Client {
    pub async fn admin_driver_list(&self) -> Result<DriverListResp> {
        self.request_without_body(Method::GET, "/admin/driver/list")
            .await
    }

    pub async fn admin_driver_names(&self) -> Result<DriverNamesResp> {
        self.request_without_body(Method::GET, "/admin/driver/names")
            .await
    }

    pub async fn admin_driver_info(&self, driver: impl Into<String>) -> Result<DriverInfoResp> {
        let query = DriverQuery {
            driver: driver.into(),
        };
        self.request_with_query(Method::GET, "/admin/driver/info", &query)
            .await
    }
}
