//! 存储浏览与「按目录运行任务」。
//!
//! 目录选择器（仅目录）与存储浏览页（含文件）原本是两份 90% 相同的实现，
//! 这里合并为一个带 `BrowseMode` 的入口，差异只体现在过滤与响应附加字段上。

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use alist::{Client, models::fs::FsListReq};
use serde_json::{Map, Value, json};

use crate::{
    admin::{
        AdminContext, alist_path,
        browse_cache::{BrowseEntry, BrowseKey, BrowseMode, CacheState, ServedListing},
        http::{Request, Response},
    },
    schedule::MODULE_ALIST2STRM,
};

use super::fields;

const BROWSE_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn browse_handler(ctx: &AdminContext, request: &Request) -> Response {
    list_handler(ctx, request, BrowseMode::DirsOnly)
}

pub(super) fn storage_list_handler(ctx: &AdminContext, request: &Request) -> Response {
    list_handler(ctx, request, BrowseMode::All)
}

fn list_handler(ctx: &AdminContext, request: &Request, mode: BrowseMode) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let alist_id = match fields::required(&body, "alist", "alist（AList 客户端 ID）") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let path = alist_path::normalize(body.get("path").and_then(Value::as_str).unwrap_or("/"));
    // 只有存储浏览页会真的「刷新目录」；目录选择器永远走上游缓存。
    let refresh = mode == BrowseMode::All && fields::flag(&body, "refresh");

    let client = match ready_alist_client(ctx, &alist_id) {
        Ok(client) => client,
        Err(response) => return response,
    };

    let started = Instant::now();
    let key = BrowseKey::new(alist_id.clone(), mode, path.clone());
    let fetch_path = path.clone();
    let dirs_only = mode == BrowseMode::DirsOnly;
    let served = ctx.handle.block_on(async move {
        let cache = Arc::clone(&ctx.browse_cache);
        cache
            .get_or_fetch(key, refresh, move |force| async move {
                fetch_entries(client, fetch_path, force, dirs_only).await
            })
            .await
    });

    let served = match served {
        Ok(served) => served,
        Err(message) => {
            return Response::json(
                502,
                &json!({ "message": format!("读取目录失败：{}", humanize_fetch_error(message)) }),
            );
        }
    };

    let elapsed = started.elapsed();
    let mut meta = Map::new();
    meta.insert("alist".to_string(), json!(alist_id));
    meta.insert("path".to_string(), json!(path));
    meta.insert(
        "parent".to_string(),
        match alist_path::parent(&path) {
            Some(parent) => json!(parent),
            None => Value::Null,
        },
    );
    meta.insert(
        "cached".to_string(),
        json!(served.state != CacheState::Miss),
    );
    meta.insert(
        "stale".to_string(),
        json!(served.state == CacheState::Stale),
    );
    meta.insert("took_ms".to_string(), json!(elapsed.as_millis() as u64));
    if mode == BrowseMode::All {
        meta.insert("refreshed".to_string(), json!(refresh));
        meta.insert("entries_total".to_string(), json!(served.entries_len));
    }

    let body = json_with_entries(&Value::Object(meta), served.entries_json.as_str());
    browse_response(body, &served, elapsed)
}

pub(super) fn storage_run_handler(ctx: &AdminContext, request: &Request) -> Response {
    let body = match request.json_body() {
        Ok(body) => body,
        Err(message) => return Response::text(400, message),
    };

    let alist_id = match fields::required(&body, "alist", "alist（AList 客户端 ID）") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let raw_path = body.get("path").and_then(Value::as_str).unwrap_or_default();
    if !raw_path.starts_with('/') {
        return Response::json(
            400,
            &json!({ "message": "目录路径必须是 AList 上的绝对路径，以 `/` 开头" }),
        );
    }
    let path = alist_path::normalize(raw_path);

    if let Err(response) = ready_alist_client(ctx, &alist_id) {
        return response;
    }

    let matches: Vec<String> = ctx.store.with_config(|config| {
        config
            .alist2strm_tasks
            .iter()
            .filter(|task| task.alist == alist_id && alist_path::is_under(&path, &task.source_dir))
            .map(|task| task.id.clone())
            .collect()
    });
    let Some(task_id) = matches.first() else {
        return Response::json(
            404,
            &json!({
                "message": format!("目录「{path}」没有关联的 Alist2Strm 任务"),
            }),
        );
    };
    if matches.len() > 1 {
        return Response::json(
            409,
            &json!({
                "message": format!("目录「{path}」匹配到多个任务（{}），请检查任务的源路径配置", matches.join("、")),
            }),
        );
    }

    let run_dir = {
        let registry = ctx.runners.lock().unwrap_or_else(|err| err.into_inner());
        registry
            .get(MODULE_ALIST2STRM, task_id)
            .and_then(|task| task.run_dir)
    };
    let Some(task) = run_dir else {
        return Response::json(
            400,
            &json!({
                "message": format!("任务「{task_id}」未启用子树运行，请重新保存配置后重试"),
            }),
        );
    };

    let dir = path.clone();
    let triggered = task_id.clone();
    ctx.handle.spawn(async move {
        task(dir).await;
    });

    Response::json(
        202,
        &json!({
            "message": format!("已触发任务「{triggered}」运行目录：{path}"),
            "task_id": triggered,
            "path": path,
        }),
    )
}

fn ready_alist_client(
    ctx: &AdminContext,
    alist_id: &str,
) -> std::result::Result<Arc<Client>, Response> {
    let client = {
        let clients = ctx
            .alist_clients
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        clients.get(alist_id).map(|(client, _)| client.clone())
    };

    client.ok_or_else(|| {
        Response::json(
            404,
            &json!({
                "message": format!("AList 客户端「{alist_id}」尚未就绪，请先保存配置"),
            }),
        )
    })
}

/// 拉取一页目录：`refresh = false` 走 OpenList/AList 自身缓存，仅强制刷新时才要求重扫。
async fn fetch_entries(
    client: Arc<Client>,
    dir: String,
    refresh: bool,
    dirs_only: bool,
) -> std::result::Result<Vec<BrowseEntry>, String> {
    let req = if refresh {
        FsListReq::all_refreshed(dir.clone())
    } else {
        FsListReq::all(dir.clone())
    };

    let listing = match tokio::time::timeout(BROWSE_TIMEOUT, client.fs_list(req)).await {
        Ok(result) => result.map_err(|err| err.to_string())?,
        Err(_) => return Err("请求 AList 目录超时，请稍后重试".to_string()),
    };

    Ok(listing
        .content
        .into_iter()
        .map(|item| item.object)
        .filter(|object| !dirs_only || object.is_dir)
        .map(|object| {
            let name = object.name;
            BrowseEntry {
                path: alist_path::join(&dir, &name),
                name,
                is_dir: object.is_dir,
                size: object.size.max(0),
                modified: object.modified.timestamp(),
            }
        })
        .collect())
}

/// 把已序列化好的 entries 数组拼进响应体，避免每次命中都重新序列化大目录。
fn json_with_entries(meta: &Value, entries_json: &str) -> String {
    let text = serde_json::to_string(meta).unwrap_or_else(|_| "{}".to_string());
    let head = text.strip_suffix('}').unwrap_or(text.as_str());
    let mut body = String::with_capacity(head.len() + entries_json.len() + 16);
    body.push_str(head);
    body.push_str(",\"entries\":");
    body.push_str(entries_json);
    body.push('}');
    body
}

fn browse_response(body: String, served: &ServedListing, elapsed: Duration) -> Response {
    let upstream_ms = if served.state == CacheState::Miss {
        served.upstream_ms
    } else {
        0
    };
    let total_ms = elapsed.as_secs_f64() * 1000.0;
    let cache_ms = if served.state == CacheState::Miss {
        0.0
    } else {
        total_ms
    };
    let timing =
        format!("cache;dur={cache_ms:.2}, alist;dur={upstream_ms:.2}, total;dur={total_ms:.2}");

    Response::new(200, "application/json; charset=utf-8", body)
        .with_header("Server-Timing", timing)
        .with_header("X-AutoFilm-Cache", served.state.as_str())
        .with_header(
            "X-AutoFilm-Upstream",
            if served.is_forced_refresh() {
                "refreshed"
            } else {
                "cached"
            },
        )
}

fn humanize_fetch_error(message: String) -> String {
    let lower = message.to_lowercase();
    if lower.contains("error sending request")
        || lower.contains("connect")
        || lower.contains("dns")
        || lower.contains("timed out")
    {
        return "无法连接到 AList，请检查服务器地址与网络是否可达".to_string();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splices_cached_entries_json_into_response() {
        let body = json_with_entries(
            &json!({ "alist": "demo", "path": "/", "parent": null }),
            r#"[{"name":"动漫","path":"/动漫"}]"#,
        );
        assert!(body.starts_with('{') && body.ends_with('}'));
        assert!(body.contains(r#""entries":[{"name":"动漫","path":"/动漫"}]"#));
        assert!(body.contains(r#""alist":"demo""#));
    }
}
