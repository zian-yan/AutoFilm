//! 任务触发与任务日志。
//!
//! 面板触发的任务统一走全局信号量：一次「运行所有」可能瞬间提交几十个任务，
//! 不加闸门会同时把运行时与 AList 连接打满。

use std::sync::Arc;

use serde_json::json;
use tracing::info;

use super::fields;
use crate::{
    admin::{
        AdminContext,
        http::{Request, Response},
    },
    schedule::RegisteredTask,
};

const MAX_MODULE_LEN: usize = 64;
const MAX_TASK_ID_LEN: usize = 256;

pub(super) fn run_handler(ctx: &AdminContext, request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let module = fields::text(&body, "module");
    let id = match fields::text_limited(&body, "id", MAX_TASK_ID_LEN) {
        Ok(id) => id,
        Err(response) => return response,
    };
    if module.is_empty() || id.is_empty() {
        return Response::json(400, &json!({ "message": "请求体需要 module 与 id" }));
    }
    if module.len() > MAX_MODULE_LEN {
        return Response::json(400, &json!({ "message": "module 过长" }));
    }

    let task = {
        let registry = ctx.runners.lock().unwrap_or_else(|err| err.into_inner());
        registry.get(&module, &id)
    };

    let Some(task) = task else {
        return Response::json(
            404,
            &json!({ "message": format!("任务「{id}」不存在或尚未就绪，请先保存配置") }),
        );
    };

    let record = crate::task_state::queue(task.module, &task.id);
    spawn_task(ctx, task, record.run_id);
    Response::json(
        202,
        &json!({ "message": format!("已触发任务「{id}」，执行结果见日志"), "run_id": record.run_id }),
    )
}

pub(super) fn run_all_handler(ctx: &AdminContext, request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let module = fields::text(&body, "module");
    if module.is_empty() {
        return Response::json(400, &json!({ "message": "请求体需要 module" }));
    }

    let tasks = {
        let registry = ctx.runners.lock().unwrap_or_else(|err| err.into_inner());
        registry.by_module(&module)
    };

    if tasks.is_empty() {
        return Response::json(
            404,
            &json!({ "message": "该分区下还没有可运行的任务，请先添加并保存配置" }),
        );
    }

    let count = tasks.len();
    let mut runs = serde_json::Map::new();
    for task in tasks {
        let record = crate::task_state::queue(task.module, &task.id);
        runs.insert(record.key.clone(), json!(record.run_id));
        spawn_task(ctx, task, record.run_id);
    }

    Response::json(
        202,
        &json!({ "message": format!("已触发 {count} 个任务，执行结果见日志"), "count": count, "runs": runs }),
    )
}

pub(super) fn task_log_handler(request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let module = match fields::text_limited(&body, "module", MAX_MODULE_LEN) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let id = match fields::text_limited(&body, "id", MAX_TASK_ID_LEN) {
        Ok(value) => value,
        Err(response) => return response,
    };
    if module.is_empty() || id.is_empty() {
        return Response::json(400, &json!({ "message": "请求体需要 module 与 id" }));
    }

    let key = crate::task_log::task_key(&module, &id);
    // since 缺省（首次打开弹窗）时后端回整段并置 reset，前端据此整体重绘。
    let since = body.get("since").and_then(serde_json::Value::as_u64);
    let slice = crate::task_log::get()
        .map(|store| store.read_since(&key, since))
        .unwrap_or_else(|| crate::task_log::LogSlice {
            lines: Vec::new(),
            base_seq: 0,
            next_seq: 0,
            reset: true,
        });
    let running = crate::task_state::is_active(&key)
        || crate::schedule::running_tasks()
            .iter()
            .any(|item| item == &key);

    Response::json(
        200,
        &json!({
            "key": key,
            "lines": slice.lines,
            "base_seq": slice.base_seq,
            "next_seq": slice.next_seq,
            "reset": slice.reset,
            "running": running,
            "limit": crate::task_log::MAX_LINES,
        }),
    )
}

pub(super) fn spawn_task(ctx: &AdminContext, task: RegisteredTask, run_id: u64) {
    info!(
        module = task.module,
        task_id = %task.id,
        source = "panel",
        "面板触发任务立即运行"
    );

    // 先拿全局闸门再执行：「运行所有」一次点几十个任务时排队，而不是同时压满运行时。
    let slots = Arc::clone(&ctx.task_slots);
    ctx.handle.spawn(async move {
        let Ok(_permit) = slots.acquire_owned().await else {
            crate::task_state::finish(
                run_id,
                crate::task_state::RunState::Cancelled,
                Some("面板任务闸门已关闭".into()),
            );
            return;
        };
        crate::task_state::mark_running(run_id);
        let result =
            futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe((task.run)())).await;
        match result {
            Ok(executed) => {
                let state = if executed {
                    crate::task_state::RunState::Finished
                } else {
                    crate::task_state::RunState::Cancelled
                };
                let error = (!executed).then(|| "本次触发已跳过，请查看任务日志".to_string());
                crate::task_state::finish(run_id, state, error);
            }
            Err(_) => crate::task_state::finish(
                run_id,
                crate::task_state::RunState::Failed,
                Some("任务执行异常中止，请查看日志".into()),
            ),
        }
    });
}
