//! MediaWarp 托管页：配置预览、日志、重启与从文件导入。
//!
//! 预览与导入都返回**脱敏副本**：这两条出口的内容会直接进入浏览器与前端状态，
//! 而 `server.auth` 是媒体服务器 API Key，和配置导出一样属于凭据。

use std::sync::mpsc as std_mpsc;

use serde_json::{Value, json};

use crate::{
    admin::{
        APPLY_TIMEOUT, AdminCommand, AdminContext,
        http::{Request, Response},
    },
    config::SECRET_MASK,
    mediawarp::{self, MediaWarpConfig},
};

fn masked(config: &MediaWarpConfig) -> MediaWarpConfig {
    let mut masked = config.clone();
    if !masked.server.auth.is_empty() {
        masked.server.auth = SECRET_MASK.to_string();
    }
    masked
}

pub(super) fn preview_handler(ctx: &AdminContext) -> Response {
    let config = ctx.store.snapshot().config.mediawarp;
    let path = ctx.mediawarp.resolve_path(&config.config_path);
    match mediawarp::render_yaml(&masked(&config)) {
        Ok(yaml) => Response::json(
            200,
            &json!({ "yaml": yaml, "path": path.display().to_string() }),
        ),
        Err(message) => Response::json(500, &json!({ "message": message })),
    }
}

pub(super) fn log_handler(ctx: &AdminContext, request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };
    let raw = body
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(source) = mediawarp::LogSource::parse(raw) else {
        return Response::json(
            400,
            &json!({ "message": "source 只能是 service 或 access" }),
        );
    };

    let config = ctx.store.snapshot().config.mediawarp;
    let file_enabled = match source {
        mediawarp::LogSource::Service => config.log.service.file,
        mediawarp::LogSource::Access => config.log.access.file,
    };

    let dir = ctx.mediawarp.log_dir();
    // since 由前端上一轮的 (day, offset) 原样回传；缺省或结构不对时按整段读取处理。
    let since = body.get("since").and_then(|value| {
        let day = value.get("day").and_then(Value::as_str)?;
        let offset = value.get("offset").and_then(Value::as_u64)?;
        Some((day.to_string(), offset))
    });
    let snapshot = mediawarp::logs::read_since(&dir, source, since);

    Response::json(
        200,
        &json!({
            "source": snapshot.source,
            "dir": dir.display().to_string(),
            "path": snapshot.path,
            "day": snapshot.day,
            "lines": snapshot.lines,
            "truncated": snapshot.truncated,
            "offset": snapshot.offset,
            "reset": snapshot.reset,
            "file_enabled": file_enabled,
            "managed": config.enable,
            "limit": mediawarp::logs::MAX_LINES,
        }),
    )
}

pub(super) fn restart_handler(ctx: &AdminContext) -> Response {
    let (reply, receiver) = std_mpsc::sync_channel(1);
    if ctx
        .commands
        .blocking_send(AdminCommand::MediaWarpRestart { reply })
        .is_err()
    {
        return Response::text(503, "配置内核已停止，无法重启 MediaWarp");
    }

    let status = || ctx.mediawarp.status_json();
    match receiver.recv_timeout(APPLY_TIMEOUT) {
        Ok(Ok(note)) => Response::json(200, &json!({ "message": note, "status": status() })),
        Ok(Err(message)) => Response::json(500, &json!({ "message": message, "status": status() })),
        Err(std_mpsc::RecvTimeoutError::Timeout) => {
            Response::text(503, "等待 MediaWarp 重启超时，请稍后刷新面板确认服务状态")
        }
        Err(std_mpsc::RecvTimeoutError::Disconnected) => {
            Response::text(500, "等待 MediaWarp 重启结果失败")
        }
    }
}

pub(super) fn import_handler(ctx: &AdminContext) -> Response {
    let current = ctx.store.snapshot().config.mediawarp;
    let path = ctx.mediawarp.resolve_path(&current.config_path);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            return Response::json(
                404,
                &json!({ "message": format!("读取 {} 失败: {err}", path.display()) }),
            );
        }
    };

    match mediawarp::parse_into(&text, &current) {
        Ok(config) => Response::json(
            200,
            &json!({ "config": masked(&config), "path": path.display().to_string() }),
        ),
        Err(message) => Response::json(422, &json!({ "message": message })),
    }
}
