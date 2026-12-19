//! 插件管理接口：读取插件与可选任务目录、保存配置、试运行与运行。
//!
//! 运行统一走异步 + 内存状态：.strm 文件可能分布在多层目录里，同步处理会把
//! HTTP 连接线程占住；触发后立即返回 202，由面板轮询 `/api/plugins` 取结果。
//! 同一时间只允许一个插件任务，避免两次改写交叉写同一个文件。

use std::{collections::HashSet, sync::Arc};

use serde_json::{Value, json};
use tracing::{info, warn};

use crate::{
    admin::{
        AdminContext, ApplyError,
        http::{Request, Response},
    },
    plugin::{self, strm_url_switch::RunTarget},
};

const MAX_TASK_IDS: usize = 64;
const MAX_TASK_ID_LEN: usize = 256;

pub(super) fn plugins_handler(ctx: &AdminContext) -> Response {
    let snapshot = ctx.plugins.snapshot();
    Response::json(
        200,
        &json!({
            "config_path": ctx.plugins.path().display().to_string(),
            "version": snapshot.version,
            "config": snapshot.config.strm_url_switch,
            "task_options": task_options(ctx),
            "runtime": runtime_json(ctx),
        }),
    )
}

/// 轮询专用：只回运行状态，不重复探测任务目录（目标目录可能在网络盘上）。
pub(super) fn runtime_handler(ctx: &AdminContext) -> Response {
    Response::json(
        200,
        &json!({
            "version": ctx.plugins.version(),
            "runtime": runtime_json(ctx),
        }),
    )
}

pub(super) fn save_handler(ctx: &AdminContext, request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let Some(expected) = base_version(&body) else {
        return missing_base_version();
    };
    let Some(value) = body.get("config").cloned() else {
        return Response::json(400, &json!({ "message": "请求体缺少 config 字段" }));
    };

    let config: plugin::strm_url_switch::StrmUrlSwitchConfig = match serde_json::from_value(value) {
        Ok(config) => config,
        Err(err) => {
            return Response::json(
                400,
                &json!({
                    "message": format!("插件配置结构不正确: {err}"),
                    "errors": [ { "field": "", "message": err.to_string() } ],
                }),
            );
        }
    };

    let issues = config.validate();
    if !issues.is_empty() {
        return Response::json(
            422,
            &json!({
                "message": format!("插件配置校验未通过（{} 处问题）", issues.len()),
                "errors": issues,
            }),
        );
    }

    let mut next = ctx.plugins.snapshot().config;
    next.strm_url_switch = config;

    match ctx.plugins.apply_if_version(next, expected) {
        Ok(version) => Response::json(
            200,
            &json!({ "message": "插件配置已保存", "version": version }),
        ),
        Err(ApplyError::Conflict(version)) => Response::json(
            409,
            &json!({
                "message": format!(
                    "插件配置已被其他会话修改（当前版本 {version}），请刷新页面后再保存"
                ),
                "version": version,
            }),
        ),
        Err(ApplyError::Write(message)) => Response::json(
            500,
            &json!({ "message": format!("写入插件配置文件失败: {message}") }),
        ),
    }
}

pub(super) fn preview_handler(ctx: &AdminContext, request: &Request) -> Response {
    trigger(ctx, request, true)
}

pub(super) fn run_handler(ctx: &AdminContext, request: &Request) -> Response {
    trigger(ctx, request, false)
}

fn trigger(ctx: &AdminContext, request: &Request, dry_run: bool) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let task_ids = match parse_task_ids(&body) {
        Ok(ids) => ids,
        Err(response) => return response,
    };

    let snapshot = ctx.plugins.snapshot();
    let issues = snapshot.config.strm_url_switch.validate_for_run();
    if !issues.is_empty() {
        return Response::json(
            422,
            &json!({
                "message": "插件配置不完整，请先在插件页保存可用的映射规则",
                "errors": issues,
            }),
        );
    }

    let targets = match resolve_targets(ctx, &task_ids) {
        Ok(targets) => targets,
        Err(response) => return response,
    };

    let output_guard = match crate::output_lock::output_lock()
        .try_acquire_dirs(targets.iter().map(|target| target.target_dir.clone()))
    {
        Some(guard) => guard,
        None => {
            return Response::json(
                409,
                &json!({ "message": "目标输出目录正在被生成任务或另一个 STRM 改写占用，请稍后重试" }),
            );
        }
    };

    start(
        ctx,
        snapshot.config.strm_url_switch,
        targets,
        dry_run,
        task_ids.len(),
        output_guard,
    )
}

fn start(
    ctx: &AdminContext,
    config: plugin::strm_url_switch::StrmUrlSwitchConfig,
    targets: Vec<RunTarget>,
    dry_run: bool,
    requested: usize,
    output_guard: crate::output_lock::LeaseGuard,
) -> Response {
    let started_at = now_rfc3339();
    {
        let mut runtime = ctx
            .plugin_runtime
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if runtime.running {
            return Response::json(
                409,
                &json!({ "message": "插件正在运行，请等待本次执行结束后再触发" }),
            );
        }
        runtime.running = true;
        runtime.mode = Some(if dry_run { "preview" } else { "run" });
        runtime.started_at = Some(started_at);
    }

    info!(
        plugin = "strm_url_switch",
        dry_run,
        task_count = targets.len(),
        "插件任务开始执行"
    );

    let state = Arc::clone(&ctx.plugin_runtime);
    ctx.handle.spawn(async move {
        let report = match tokio::task::spawn_blocking(move || {
            let _guard = output_guard;
            plugin::strm_url_switch::execute(&config, &targets, dry_run)
        })
        .await
        {
            Ok(report) => report,
            Err(err) => {
                plugin::strm_url_switch::RunReport::failed(format!("插件执行线程异常结束：{err}"))
            }
        };

        let summary = format!(
            "{}完成：扫描 {} 个 .strm，改写 {}，已为目标地址 {}，未匹配 {}，失败 {}，耗时 {}ms",
            if dry_run {
                "插件预览"
            } else {
                "插件运行"
            },
            report.file_count,
            report.rewritten_count,
            report.already_count,
            report.unmatched_count,
            report.failed_count,
            report.duration_ms
        );
        if report.errors.is_empty() && report.failed_count == 0 {
            info!(plugin = "strm_url_switch", "{summary}");
        } else {
            warn!(plugin = "strm_url_switch", "{summary}");
        }

        let mut runtime = state.lock().unwrap_or_else(|err| err.into_inner());
        runtime.running = false;
        runtime.mode = None;
        runtime.last = Some(report);
    });

    Response::json(
        202,
        &json!({
            "message": if dry_run {
                format!("已开始预览 {requested} 个任务目录，完成后显示将改写的文件")
            } else {
                format!("已开始运行插件，共 {requested} 个任务目录，完成后显示替换结果")
            },
            "mode": if dry_run { "preview" } else { "run" },
        }),
    )
}

/// 每个可选目录都来自一个 Strm 任务的输出目录：目录与任务一一对应，
/// 因此多选就是多任务，单选就是单任务，不会出现「同一目录归属两个任务」。
fn task_options(ctx: &AdminContext) -> Vec<Value> {
    ctx.store.with_config(|config| {
        config
            .alist2strm_tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| !task.id.trim().is_empty())
            .map(|(index, task)| {
                let path = &task.target_dir;
                let (state, exists) = match std::fs::metadata(path) {
                    Ok(meta) if meta.is_dir() => ("ready", true),
                    Ok(_) => ("not_dir", false),
                    Err(_) => ("missing", false),
                };
                json!({
                    "index": index,
                    "id": task.id,
                    "target_dir": path.display().to_string(),
                    "exists": exists,
                    "state": state,
                })
            })
            .collect()
    })
}

fn parse_task_ids(body: &Value) -> Result<Vec<String>, Response> {
    let Some(value) = body.get("task_ids") else {
        return Err(Response::json(
            400,
            &json!({ "message": "请求体需要 task_ids（任务 ID 数组）" }),
        ));
    };
    let Some(items) = value.as_array() else {
        return Err(Response::json(
            400,
            &json!({ "message": "task_ids 必须是数组，单选时传一个元素即可" }),
        ));
    };
    if items.is_empty() {
        return Err(Response::json(
            400,
            &json!({ "message": "请至少选择一个任务目录" }),
        ));
    }
    if items.len() > MAX_TASK_IDS {
        return Err(Response::json(
            400,
            &json!({ "message": format!("一次最多选择 {MAX_TASK_IDS} 个任务目录") }),
        ));
    }

    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for item in items {
        let Some(raw) = item.as_str() else {
            return Err(Response::json(
                400,
                &json!({ "message": "task_ids 只能包含任务 ID 字符串" }),
            ));
        };
        let id = raw.trim();
        if id.is_empty() {
            continue;
        }
        if id.len() > MAX_TASK_ID_LEN {
            return Err(Response::json(400, &json!({ "message": "任务 ID 过长" })));
        }
        if seen.insert(id.to_string()) {
            ids.push(id.to_string());
        }
    }

    if ids.is_empty() {
        return Err(Response::json(
            400,
            &json!({ "message": "请至少选择一个任务目录" }),
        ));
    }
    Ok(ids)
}

fn resolve_targets(ctx: &AdminContext, ids: &[String]) -> Result<Vec<RunTarget>, Response> {
    ctx.store.with_config(|config| {
        let mut targets = Vec::with_capacity(ids.len());
        let mut missing = Vec::new();
        for id in ids {
            match config.alist2strm_tasks.iter().find(|task| &task.id == id) {
                Some(task) => targets.push(RunTarget {
                    task_id: task.id.clone(),
                    target_dir: task.target_dir.clone(),
                }),
                None => missing.push(id.clone()),
            }
        }

        if missing.is_empty() {
            return Ok(targets);
        }
        Err(Response::json(
            404,
            &json!({
                "message": format!(
                    "任务「{}」不存在，可能已被删除或改名；请刷新页面后重新选择",
                    missing.join("、")
                ),
            }),
        ))
    })
}

fn runtime_json(ctx: &AdminContext) -> Value {
    let runtime = ctx
        .plugin_runtime
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    json!({
        "running": runtime.running,
        "mode": runtime.mode,
        "started_at": runtime.started_at,
        "last": runtime.last,
    })
}

fn base_version(body: &Value) -> Option<u64> {
    body.get("base_version").and_then(Value::as_u64)
}

fn missing_base_version() -> Response {
    Response::json(
        400,
        &json!({
            "message": "请求体缺少 base_version，无法确认插件配置的修改基线；请刷新页面后重试",
            "errors": [],
        }),
    )
}

fn now_rfc3339() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
