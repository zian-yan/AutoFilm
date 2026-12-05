//! 登录与退出：凭据校验、失败计数与 Cookie 下发。

use serde_json::{Value, json};
use tracing::info;

use crate::admin::{
    AdminContext, auth,
    http::{Request, Response},
};

use super::security::{cleared_cookie, is_https, session_cookie};

pub(super) fn login_handler(ctx: &AdminContext, request: &Request) -> Response {
    let auth = ctx.auth();
    if !auth.enabled() {
        return Response::json(400, &json!({ "message": "面板未设置访问密码，无需登录" }));
    }

    if request.header("x-autofilm-request") != Some("1") {
        return Response::text(403, "缺少 X-AutoFilm-Request 请求头，请通过登录页操作");
    }

    let client = auth.client_key(&request.remote_addr, request.header("x-forwarded-for"));
    if let Some(remaining) = ctx.guard.locked_remaining(&client) {
        return Response::json(
            429,
            &json!({ "message": format!("失败次数过多，请在 {remaining} 秒后重试") }),
        );
    }

    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::json(400, &json!({ "message": message })),
    };
    let username = body
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let password = body
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if !auth.verify_credentials(username, password) {
        ctx.guard.register_failure(&client);
        // 用户名来自请求体：进日志前先净化控制字符，避免伪造整行日志。
        let logged = auth::sanitize_log_field(username, auth::LOG_FIELD_MAX);
        info!(peer = %request.remote_addr, client = %client, username = %logged, "面板登录失败");
        return Response::json(401, &json!({ "message": "用户名或密码错误" }));
    }

    ctx.guard.reset(&client);
    let Some(token) = ctx.sessions.issue() else {
        return Response::json(500, &json!({ "message": "签发会话失败，请重试" }));
    };
    let logged = auth::sanitize_log_field(username, auth::LOG_FIELD_MAX);
    info!(peer = %request.remote_addr, client = %client, username = %logged, "面板登录成功");

    let secure = is_https(request, auth.trusted_proxies(), auth.https());
    Response::json(200, &json!({ "ok": true })).with_header(
        "Set-Cookie",
        session_cookie(&token, auth::SESSION_TTL.as_secs(), secure),
    )
}

pub(super) fn logout_handler(ctx: &AdminContext, request: &Request) -> Response {
    if let Some(token) = auth::session_from_cookie(request.header("cookie")) {
        ctx.sessions.revoke(token);
    }
    info!(peer = %request.remote_addr, "面板退出登录");

    let auth = ctx.auth();
    let secure = is_https(request, auth.trusted_proxies(), auth.https());
    Response::json(200, &json!({ "ok": true })).with_header("Set-Cookie", cleared_cookie(secure))
}
