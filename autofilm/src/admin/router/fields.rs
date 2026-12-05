//! 请求体字段的统一读取：缺省值、去空白与长度上限只有一处实现。
//!
//! 之前每个 handler 都手写一遍 `body.get(k).and_then(as_str).unwrap_or_default()
//! .trim().to_string()`，同类接口的校验强度也各不相同（`/api/task-log` 限长、
//! `/api/run` 不限），这里收敛成一组小工具。

use serde_json::Value;

use crate::admin::http::Response;

/// 取字符串并去空白；缺失或类型不对时返回空串（与旧行为一致）。
pub(super) fn text(body: &Value, key: &str) -> String {
    body.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 取字符串并限长；超限时直接给出 400 响应。
pub(super) fn text_limited(
    body: &Value,
    key: &str,
    max: usize,
) -> std::result::Result<String, Response> {
    let value = text(body, key);
    if value.len() > max {
        return Err(Response::json(
            400,
            &serde_json::json!({ "message": format!("字段 {key} 过长（上限 {max} 字节）") }),
        ));
    }
    Ok(value)
}

/// 取布尔值，缺省为 `false`。
pub(super) fn flag(body: &Value, key: &str) -> bool {
    body.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// 必填字符串：空值时给出带字段说明的 400。
pub(super) fn required(
    body: &Value,
    key: &str,
    hint: &str,
) -> std::result::Result<String, Response> {
    let value = text(body, key);
    if value.is_empty() {
        return Err(Response::json(
            400,
            &serde_json::json!({ "message": format!("请求体需要 {hint}") }),
        ));
    }
    Ok(value)
}
