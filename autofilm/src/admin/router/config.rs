//! 配置读写：状态快照、导出、保存（乐观锁）与手工重载。

use std::sync::mpsc as std_mpsc;

use serde_json::{Value, json};

use crate::{
    admin::{
        APPLY_TIMEOUT, AdminCommand, AdminContext, ApplyOutcome, ReloadSource,
        http::{Request, Response},
    },
    config::Config,
    web_config::WebConfig,
};

pub(crate) fn state_handler(ctx: &AdminContext) -> Response {
    // 脱敏配置与 schema 都按版本缓存、直接拼接已序列化文本：轮询路径不再做整份
    // 配置深拷贝与全量序列化。
    let snapshot = match ctx.state_snapshot() {
        Ok(snapshot) => snapshot,
        Err(message) => return Response::text(500, message),
    };
    // 只读锁内取几个标量，不克隆整份 WebConfig。
    let (watch_file, listen, password_set) = ctx
        .web_store
        .with_config(|web| (web.watch_file, web.listen.clone(), !web.password.is_empty()));

    let app = json!({
        "name": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "config_path": ctx.config_path.display().to_string(),
        "web_config_path": ctx.web_config_path.display().to_string(),
        "timezone": ctx.timezone.clone(),
        "watch_file": watch_file,
        "listen": listen,
        "auth_enabled": password_set,
        "password_set": password_set,
        "started_at": ctx.started_at.clone(),
    });

    // 首屏只回配置与 schema：`runtime` 由 `/api/runtime` 承担（前端本就在轮询它），
    // 因此这里不再包含 next_runs 这类几乎每次都在变的字段。
    let body = format!(
        "{{\"app\":{app},\"version\":{},\"config\":{},\"web_version\":{},\"web\":{},\"schema\":{}}}",
        snapshot.version,
        snapshot.config_json,
        snapshot.web_version,
        snapshot.web_json,
        ctx.schema_json,
    );

    // 版本号就是天然的内容指纹：配置没变时浏览器带 If-None-Match 回源可直接 304。
    // 必须配 `private, no-cache`（可缓存但每次回源校验）——默认的 no-store 会让浏览器
    // 根本不保存响应，条件请求就永远不会发生。
    Response::new(200, "application/json; charset=utf-8", body)
        .with_etag(format!(
            "\"v{}-{}\"",
            snapshot.version, snapshot.web_version
        ))
        .with_header("Cache-Control", "private, no-cache")
}

pub(super) fn runtime_handler(ctx: &AdminContext) -> Response {
    Response::json(
        200,
        &json!({
            "runtime": ctx.runtime_json(),
            "version": ctx.store.version(),
            "web_version": ctx.web_store.version(),
        }),
    )
}

pub(super) fn config_yaml_handler(ctx: &AdminContext) -> Response {
    match serde_yaml_ng::to_string(&ctx.store.snapshot().config.masked()) {
        Ok(yaml) => {
            let mut text = String::from(
                "# 敏感字段已在导出时替换为占位符（密码 / 令牌 / API Key），\n\
                 # 本文件不能直接用于启动；需要完整配置请直接查看磁盘上的 config.yaml。\n\n",
            );
            text.push_str(&yaml);
            Response::new(200, "text/yaml; charset=utf-8", text)
        }
        Err(err) => Response::text(500, format!("序列化业务配置失败: {err}")),
    }
}

pub(super) fn web_yaml_handler(ctx: &AdminContext) -> Response {
    match serde_yaml_ng::to_string(&ctx.web_store.snapshot().config.masked()) {
        Ok(yaml) => Response::new(200, "text/yaml; charset=utf-8", yaml),
        Err(err) => Response::text(500, format!("序列化面板配置失败: {err}")),
    }
}

pub(super) fn save_config_handler(ctx: &AdminContext, request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let Some(expected) = base_version(&body) else {
        return missing_base_version("业务配置");
    };

    let Some(config_value) = body.get("config").cloned() else {
        return Response::text(400, "请求体缺少 config 字段");
    };

    let mut config: Config = match serde_json::from_value(config_value) {
        Ok(config) => config,
        Err(err) => {
            return Response::json(
                400,
                &json!({
                    "message": format!("配置结构不正确: {err}"),
                    "errors": [ { "field": "", "message": err.to_string() } ],
                }),
            );
        }
    };

    config.unmask(&ctx.store.snapshot().config);

    submit(ctx, config, ReloadSource::Panel, Some(expected))
}

pub(super) fn save_web_handler(ctx: &AdminContext, request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let Some(expected) = base_version(&body) else {
        return missing_base_version("面板配置");
    };

    let Some(web_value) = body.get("web").cloned() else {
        return Response::text(400, "请求体缺少 web 字段");
    };

    let mut web: WebConfig = match serde_json::from_value(web_value) {
        Ok(web) => web,
        Err(err) => {
            return Response::json(
                400,
                &json!({
                    "message": format!("面板配置结构不正确: {err}"),
                    "errors": [ { "field": "", "message": err.to_string() } ],
                }),
            );
        }
    };

    // 面板拿不到真实密码：空密码一律视为「保持不变」，只有显式 password_clear
    // 才会清空。清空是一次性动作，落盘前复位，避免下次保存再次触发。
    let current = ctx.web_store.snapshot().config;
    if web.password_clear {
        web.password.clear();
        web.password_clear = false;
    } else if web.password.is_empty() {
        web.password = current.password;
    }

    submit_web(ctx, web, ReloadSource::Panel, Some(expected))
}

pub(super) fn reload_handler(ctx: &AdminContext) -> Response {
    let config = match Config::load(&ctx.config_path) {
        Ok(config) => config,
        Err(err) => {
            return Response::json(
                400,
                &json!({
                    "message": format!("读取业务配置文件失败: {err}"),
                    "errors": [],
                }),
            );
        }
    };
    let web = match WebConfig::load(&ctx.web_config_path) {
        Ok(web) => web,
        Err(err) => {
            return Response::json(
                400,
                &json!({
                    "message": format!("读取面板配置文件失败: {err}"),
                    "errors": [],
                }),
            );
        }
    };

    let mut issues = config.validate();
    issues.extend(web.validate());
    if !issues.is_empty() {
        let message = format!("配置文件校验未通过（{} 处问题）", issues.len());
        return Response::json(422, &json!({ "message": message, "errors": issues }));
    }

    // 两份文件都先解析、校验通过才动内核；应用阶段任一份失败都按「部分成功」如实
    // 汇报（207），不能像以前那样回 400 掩盖已经生效的那一半。
    let business = submit(ctx, config, ReloadSource::Manual, None);
    let web_response = submit_web(ctx, web, ReloadSource::Manual, None);

    if business.status == 200 && web_response.status == 200 {
        return Response::json(
            200,
            &json!({ "message": "已重新读取磁盘上的 config.yaml 与 web.yaml", "errors": [] }),
        );
    }

    let mut applied = Vec::new();
    let mut failed = Vec::new();
    for (scope, label, response) in [
        ("business", "业务配置", &business),
        ("web", "面板配置", &web_response),
    ] {
        if response.status == 200 {
            applied.push(label);
        } else {
            failed.push(json!({
                "scope": scope,
                "status": response.status,
                "message": response_message(response),
            }));
        }
    }

    let message = if applied.is_empty() {
        "重新加载失败，两份配置均未生效".to_string()
    } else {
        format!(
            "重新加载部分成功：{}已生效；{}未生效",
            applied.join("、"),
            failed
                .iter()
                .filter_map(|item| item.get("scope").and_then(Value::as_str))
                .map(|scope| if scope == "web" {
                    "面板配置"
                } else {
                    "业务配置"
                })
                .collect::<Vec<_>>()
                .join("、")
        )
    };

    Response::json(
        207,
        &json!({
            "message": message,
            "applied": applied,
            "failed": failed,
            "errors": [],
        }),
    )
}

/// 乐观锁版本：面板保存必须显式携带，缺了不能猜成 0——那会一律 409，
/// 或者更糟：被当成「无校验」而静默覆盖别人的修改。
fn base_version(body: &Value) -> Option<u64> {
    body.get("base_version").and_then(Value::as_u64)
}

fn missing_base_version(label: &str) -> Response {
    Response::json(
        400,
        &json!({
            "message": format!("请求体缺少 base_version，无法确认 {label} 的修改基线；请刷新页面后重试"),
            "errors": [],
        }),
    )
}

/// 从错误响应里取回面向用户的文案，供「部分成功」汇总使用。
fn response_message(response: &Response) -> String {
    serde_json::from_slice::<Value>(&response.body)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| String::from_utf8_lossy(&response.body).to_string())
}

fn submit(
    ctx: &AdminContext,
    config: Config,
    source: ReloadSource,
    expected_version: Option<u64>,
) -> Response {
    let (reply, receiver) = std_mpsc::sync_channel(1);
    if ctx
        .commands
        .blocking_send(AdminCommand::Apply {
            config,
            source,
            expected_version,
            reply,
        })
        .is_err()
    {
        return Response::text(503, "配置内核已停止，无法应用配置");
    }

    finish(receiver, "业务配置")
}

fn submit_web(
    ctx: &AdminContext,
    web: WebConfig,
    source: ReloadSource,
    expected_version: Option<u64>,
) -> Response {
    let (reply, receiver) = std_mpsc::sync_channel(1);
    if ctx
        .commands
        .blocking_send(AdminCommand::ApplyWeb {
            web,
            source,
            expected_version,
            reply,
        })
        .is_err()
    {
        return Response::text(503, "配置内核已停止，无法应用配置");
    }

    finish(receiver, "面板配置")
}

fn finish(receiver: std_mpsc::Receiver<ApplyOutcome>, label: &str) -> Response {
    let outcome = match receiver.recv_timeout(APPLY_TIMEOUT) {
        Ok(outcome) => outcome,
        Err(std_mpsc::RecvTimeoutError::Timeout) => {
            return Response::text(503, format!("等待{label}生效超时，请稍后刷新面板确认结果"));
        }
        Err(std_mpsc::RecvTimeoutError::Disconnected) => {
            return Response::text(500, format!("等待{label}应用结果失败"));
        }
    };

    match outcome {
        ApplyOutcome::Applied(report) => {
            let message = if report.scope == "web" {
                "面板配置已保存并实时生效".to_string()
            } else {
                format!("配置已保存并生效，共 {} 个调度任务", report.scheduled_count)
            };
            Response::json(
                200,
                &json!({
                    "message": message,
                    "version": report.version,
                    "scope": report.scope,
                    "report": report,
                }),
            )
        }
        ApplyOutcome::Locked(tasks) => {
            let message = format!(
                "任务 {} 正在运行，其配置已锁定；请等任务结束后再修改",
                tasks.join("、")
            );
            Response::json(
                423,
                &json!({ "message": message, "locked_tasks": tasks, "errors": [] }),
            )
        }
        ApplyOutcome::Rejected(errors) => {
            let message = format!("{label}校验未通过（{} 处问题）", errors.len());
            Response::json(422, &json!({ "message": message, "errors": errors }))
        }
        ApplyOutcome::Conflict { scope, version } => {
            let label = if scope == "web" {
                "面板配置"
            } else {
                "业务配置"
            };
            Response::json(
                409,
                &json!({
                    "message": format!(
                        "{label}已被其他会话或外部文件修改（当前版本 {version}），请刷新页面获取最新配置后再保存"
                    ),
                    "version": version,
                    "scope": scope,
                    "errors": [],
                }),
            )
        }
        ApplyOutcome::Failed(message) => {
            Response::json(500, &json!({ "message": message, "errors": [] }))
        }
    }
}
