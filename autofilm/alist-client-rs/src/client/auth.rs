
use super::Client;
use crate::error::Result;
use crate::models::auth::{
    Generate2FaResp, LoginReq, LoginResp, MeResp, RegisterReq, Verify2FaReq,
};
use reqwest::Method;

impl Client {
    pub(crate) async fn login_with(&self, req: LoginReq) -> Result<LoginResp> {
        self.request_without_refresh(Method::POST, "/auth/login", Some(&req))
            .await
    }

    pub async fn login_hash_with(&self, req: LoginReq) -> Result<LoginResp> {
        self.request_without_refresh(Method::POST, "/auth/login/hash", Some(&req))
            .await
    }

    pub async fn register(&self, req: RegisterReq) -> Result<()> {
        self.request(Method::POST, "/auth/register", Some(&req), false)
            .await
    }

    pub async fn generate_2fa(&self) -> Result<Generate2FaResp> {
        self.request_without_body(Method::POST, "/auth/2fa/generate")
            .await
    }

    pub async fn verify_2fa(&self, req: Verify2FaReq) -> Result<()> {
        self.request(Method::POST, "/auth/2fa/verify", Some(&req), false)
            .await
    }

    pub async fn me(&self) -> Result<MeResp> {
        self.request::<(), MeResp>(Method::GET, "/me", None, false)
            .await
    }
}
