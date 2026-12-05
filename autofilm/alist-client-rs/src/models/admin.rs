
pub mod driver;
pub mod label;
pub mod label_file_binding;
pub mod meta;
pub mod role;
pub mod setting;
pub mod storage;
pub mod task;
pub mod user;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdQuery {
    pub id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsernameQuery {
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverQuery {
    pub driver: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskIdQuery {
    pub tid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AdminPageQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<i32>,
}

impl AdminPageQuery {
    pub fn new(page: i32, per_page: i32) -> Self {
        Self {
            page: Some(page),
            per_page: Some(per_page),
        }
    }
}
