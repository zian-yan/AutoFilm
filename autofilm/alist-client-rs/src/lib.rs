
pub mod client;
pub mod error;
pub mod models;

#[cfg(test)]
mod tests;

pub use client::{Authentication, Client};
pub use error::{ApiStatusCode, ClientError, InternalErrorKind, Result};
