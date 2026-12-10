//! HTTP 路由：只负责「前置安全校验 + 分发」，具体业务在各子模块里。
//!
//! - [`auth`]：登录 / 退出
//! - [`config`]：状态、导出、保存（乐观锁）、手工重载
//! - [`tasks`]：任务触发与任务日志
//! - [`storage`]：存储浏览与按目录运行
//! - [`mediawarp`]：MediaWarp 托管页
//! - [`plugins`]：插件管理、试运行与运行
//! - [`security`]：HTTPS 判定与 Cookie 构建
//! - [`fields`]：请求体字段读取

mod auth;
// `state_handler` 的返回结构（首屏 payload 不含 runtime、ETag 由版本拼成）由
// admin::tests 直接断言，因此该子模块对 crate 内可见。
pub(super) mod config;
mod fields;
mod mediawarp;
mod plugins;
mod security;
mod storage;
mod tasks;

use serde_json::json;

use crate::admin::{
    AdminContext, assets,
    http::{Request, Response},
};

const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self'; \
     img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; \
     frame-ancestors 'none'";

pub fn dispatch(ctx: &AdminContext, request: &Request) -> Response {
    let page = |body: &'static str| {
        static_asset(
            Response::html(body).with_header("Content-Security-Policy", CONTENT_SECURITY_POLICY),
            "index.html",
        )
    };
    let auth = ctx.auth();

    if request.method == "GET" && is_login_asset(&request.path) {
        if !auth.enabled() || is_authenticated(ctx, request, &auth) {
            return Response::redirect("/");
        }
        return match request.path.as_str() {
            "/login" => page(assets::LOGIN_HTML),
            "/assets/login.css" => static_asset(
                Response::new(200, "text/css; charset=utf-8", assets::LOGIN_CSS),
                "login.css",
            ),
            _ => static_asset(
                Response::new(
                    200,
                    "application/javascript; charset=utf-8",
                    assets::LOGIN_JS,
                ),
                "login.js",
            ),
        };
    }

    if request.method == "POST" && request.path == "/api/login" {
        return auth::login_handler(ctx, request);
    }

    if request.method == "GET" && request.path == "/favicon.ico" {
        return static_asset(
            Response::new(200, "image/x-icon", assets::FAVICON_ICO),
            "favicon.ico",
        );
    }

    if request.method == "GET" && request.path == "/assets/theme.js" {
        return static_asset(
            Response::new(
                200,
                "application/javascript; charset=utf-8",
                assets::THEME_JS,
            ),
            "theme.js",
        );
    }

    // 免认证健康检查：必须在认证分支之前处理，否则容器探针拿不到 200。
    // 只回内存状态，不含路径/凭据/客户端地址。
    if request.method == "GET" && request.path == "/healthz" {
        return Response::json(200, &ctx.health_json());
    }

    if auth.enabled() {
        let client = auth.client_key(&request.remote_addr, request.header("x-forwarded-for"));
        if let Some(remaining) = ctx.guard.locked_remaining(&client) {
            let message = format!("认证失败次数过多，请在 {remaining} 秒后重试");
            return if request.path.starts_with("/api/") {
                Response::json(429, &json!({ "message": message }))
            } else {
                Response::text(429, message)
            };
        }

        if !is_authenticated(ctx, request, &auth) {
            if request.header("authorization").is_some() {
                ctx.guard.register_failure(&client);
            }
            return if request.path.starts_with("/api/") {
                Response::json(401, &json!({ "message": "登录状态已失效，请重新登录" }))
            } else {
                Response::redirect("/login")
            };
        }

        ctx.guard.reset(&client);
    }

    if matches!(request.method.as_str(), "PUT" | "POST")
        && request.header("x-autofilm-request") != Some("1")
    {
        return Response::text(403, "缺少 X-AutoFilm-Request 请求头，请通过管理面板操作");
    }

    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => page(assets::INDEX_HTML),
        ("GET", "/assets/app.css") => static_asset(
            Response::new(200, "text/css; charset=utf-8", assets::APP_CSS),
            "app.css",
        ),
        ("GET", "/assets/app.js") => static_asset(
            Response::new(200, "application/javascript; charset=utf-8", assets::APP_JS),
            "app.js",
        ),
        ("GET", "/api/state") => config::state_handler(ctx),
        ("GET", "/api/runtime") => config::runtime_handler(ctx),
        ("GET", "/api/config.yaml") => config::config_yaml_handler(ctx),
        ("GET", "/api/web.yaml") => config::web_yaml_handler(ctx),
        ("PUT", "/api/config") => config::save_config_handler(ctx, request),
        ("PUT", "/api/web") => config::save_web_handler(ctx, request),
        ("POST", "/api/run") => tasks::run_handler(ctx, request),
        ("POST", "/api/run-all") => tasks::run_all_handler(ctx, request),
        ("POST", "/api/task-log") => tasks::task_log_handler(request),
        ("POST", "/api/browse") => storage::browse_handler(ctx, request),
        ("POST", "/api/storage/list") => storage::storage_list_handler(ctx, request),
        ("POST", "/api/storage/run") => storage::storage_run_handler(ctx, request),
        ("POST", "/api/logout") => auth::logout_handler(ctx, request),
        ("POST", "/api/reload") => config::reload_handler(ctx),
        ("GET", "/api/mediawarp/preview") => mediawarp::preview_handler(ctx),
        ("POST", "/api/mediawarp/log") => mediawarp::log_handler(ctx, request),
        ("POST", "/api/mediawarp/restart") => mediawarp::restart_handler(ctx),
        ("POST", "/api/mediawarp/import") => mediawarp::import_handler(ctx),
        ("GET", "/api/plugins") => plugins::plugins_handler(ctx),
        ("GET", "/api/plugins/runtime") => plugins::runtime_handler(ctx),
        ("PUT", "/api/plugins/strm-url-switch") => plugins::save_handler(ctx, request),
        ("POST", "/api/plugins/strm-url-switch/preview") => plugins::preview_handler(ctx, request),
        ("POST", "/api/plugins/strm-url-switch/run") => plugins::run_handler(ctx, request),
        (_, path) if path.starts_with("/api/") => {
            Response::json(404, &json!({ "message": "未知接口" }))
        }
        _ => Response::text(404, "未找到该资源"),
    }
}

/// 给静态资源打 ETag，并允许浏览器带 `If-None-Match` 回源校验（命中即 304）。
/// 同时挂上启动期算好的 gzip 字节，命中 `Accept-Encoding: gzip` 时不用现压。
fn static_asset(response: Response, name: &str) -> Response {
    response
        .with_etag(assets::etag(name))
        .with_precompressed(assets::gzip(name))
        .with_header("Cache-Control", "no-cache")
}

fn is_login_asset(path: &str) -> bool {
    matches!(path, "/login" | "/assets/login.css" | "/assets/login.js")
}

fn is_authenticated(
    ctx: &AdminContext,
    request: &Request,
    auth: &crate::admin::auth::AuthConfig,
) -> bool {
    if let Some(token) = crate::admin::auth::session_from_cookie(request.header("cookie"))
        && ctx.sessions.verify(token)
    {
        return true;
    }

    auth.verify(request.header("authorization"))
}
