//! 传输层安全判定与 Cookie 构建。
//!
//! 这里的两个函数共同决定「是否按安全通道对待」：`web.https` 是显式声明，
//! 其余情况只采信可信代理的 `X-Forwarded-Proto`——任意客户端都能发这个头，
//! 若无条件采信，等于让攻击者自行决定 Secure 属性开关。

use std::net::IpAddr;

use crate::admin::{auth, http::Request, netmask::Cidr};

/// `web.https` 为真即按安全通道处理；否则仅当对端在可信代理网段内且
/// 转发头声明 https 时才认定。
pub(super) fn is_https(request: &Request, trusted: &[Cidr], declared: bool) -> bool {
    if declared {
        return true;
    }
    if trusted.is_empty() {
        return false;
    }
    let Some(peer) = request.remote_addr.parse::<IpAddr>().ok() else {
        return false;
    };
    if !trusted.iter().any(|cidr| cidr.contains(peer)) {
        return false;
    }

    request
        .header("x-forwarded-proto")
        .and_then(|value| value.split(',').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("https"))
}

/// 安全通道用 `__Host-` 前缀；明文部署沿用旧名，避免升级后完全无法登录。
pub(super) fn session_cookie(token: &str, max_age: u64, secure: bool) -> String {
    let name = if secure {
        auth::HOST_SESSION_COOKIE
    } else {
        auth::SESSION_COOKIE
    };
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")
}

pub(super) fn cleared_cookie(secure: bool) -> String {
    let name = if secure {
        auth::HOST_SESSION_COOKIE
    } else {
        auth::SESSION_COOKIE
    };
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::http::Request;

    fn request(remote: &str, headers: &[(&str, &str)]) -> Request {
        Request {
            method: "GET".to_string(),
            path: "/api/state".to_string(),
            version: "HTTP/1.1".to_string(),
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: Vec::new(),
            remote_addr: remote.to_string(),
        }
    }

    #[test]
    fn cookie_uses_host_prefix_only_over_https() {
        let secure = session_cookie("token", 60, true);
        assert!(secure.starts_with("__Host-autofilm_session=token"));
        assert!(secure.contains("; Secure"));

        let plain = session_cookie("token", 60, false);
        assert!(plain.starts_with("autofilm_session=token"));
        assert!(!plain.contains("Secure"));

        assert!(cleared_cookie(true).contains("Max-Age=0; Secure"));
    }

    #[test]
    fn https_is_declared_by_config_or_trusted_proxy() {
        assert!(!is_https(
            &request("127.0.0.1", &[("x-forwarded-proto", "https")]),
            &[],
            false
        ));
        assert!(is_https(&request("127.0.0.1", &[]), &[], true));

        let trusted = vec![Cidr::parse("172.18.0.0/16").unwrap()];
        assert!(is_https(
            &request("172.18.0.2", &[("x-forwarded-proto", "https")]),
            &trusted,
            false
        ));
        assert!(
            !is_https(
                &request("192.168.1.5", &[("x-forwarded-proto", "https")]),
                &trusted,
                false
            ),
            "不可信对端不能通过伪造转发头打开 Secure"
        );
    }
}
