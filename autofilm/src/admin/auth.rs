use std::{
    collections::HashMap,
    fmt::Write as _,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::Engine;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    admin::netmask::Cidr,
    config::{temp_path, write_private_file},
};

/// 明文部署（HTTP）使用的会话 Cookie 名。
pub const SESSION_COOKIE: &str = "autofilm_session";
/// HTTPS 部署使用的会话 Cookie 名；`__Host-` 前缀强制要求 Secure + Path=/ 且无 Domain。
pub const HOST_SESSION_COOKIE: &str = "__Host-autofilm_session";
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_SESSIONS: usize = 128;
/// 版本 2 起凭据指纹改为「每机盐 + PBKDF2」，旧文件按「没有会话」处理。
const SESSION_FILE_VERSION: u32 = 2;
const SALT_BYTES: usize = 16;
/// PBKDF2 迭代次数：只在登录、启动与换密码时各算一次，不在请求热路径上。
const CREDENTIAL_ITERATIONS: u32 = 120_000;
/// 日志字段最大长度，避免超长用户名把单行日志撑爆。
pub const LOG_FIELD_MAX: usize = 64;

const MAX_FAILURES: u32 = 8;
const LOCKOUT: Duration = Duration::from_secs(60);
const FAILURE_WINDOW: Duration = Duration::from_secs(300);
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const MAX_TRACKED_SOURCES: usize = 4096;

#[derive(Clone)]
pub struct AuthConfig {
    username: String,
    password: String,
    trusted_proxies: Vec<Cidr>,
    https: bool,
}

impl AuthConfig {
    pub fn new(username: String, password: String) -> Self {
        Self {
            username,
            password,
            trusted_proxies: Vec::new(),
            https: false,
        }
    }

    /// 附带面板的传输安全上下文：可信代理网段与「是否经 HTTPS 提供」。
    pub fn with_security(mut self, trusted_proxies: Vec<Cidr>, https: bool) -> Self {
        self.trusted_proxies = trusted_proxies;
        self.https = https;
        self
    }

    pub fn trusted_proxies(&self) -> &[Cidr] {
        &self.trusted_proxies
    }

    pub fn https(&self) -> bool {
        self.https
    }

    /// 限流与审计用的客户端标识。
    ///
    /// 只有来自 [`Self::trusted_proxies`] 的对端才采信 `X-Forwarded-For`：链上出现
    /// 非法地址时整条头作废（宁可退回对端地址，也不按半截链计算出可伪造的 key）。
    pub fn client_key(&self, peer: &str, forwarded_for: Option<&str>) -> String {
        let Ok(peer_ip) = peer.parse::<std::net::IpAddr>() else {
            return peer.to_string();
        };
        if self.trusted_proxies.is_empty() {
            return peer_ip.to_string();
        }

        let chain = match forwarded_for {
            Some(value) => {
                let mut hops = Vec::new();
                let mut valid = true;
                for part in value.split(',') {
                    match part.trim().parse::<std::net::IpAddr>() {
                        Ok(ip) => hops.push(ip),
                        Err(_) => {
                            valid = false;
                            break;
                        }
                    }
                }
                if valid { hops } else { Vec::new() }
            }
            None => Vec::new(),
        };

        crate::admin::netmask::client_from_chain(peer_ip, &chain, &self.trusted_proxies).to_string()
    }

    pub fn enabled(&self) -> bool {
        !self.password.is_empty()
    }

    pub fn verify(&self, header: Option<&str>) -> bool {
        let Some(value) = header else {
            return false;
        };

        let mut parts = value.splitn(2, ' ');
        let scheme = parts.next().unwrap_or_default();
        let Some(payload) = parts.next() else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("Basic") {
            return false;
        }

        let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(payload.trim()) else {
            return false;
        };
        let Ok(text) = String::from_utf8(decoded) else {
            return false;
        };
        let Some((username, password)) = text.split_once(':') else {
            return false;
        };

        self.verify_credentials(username, password)
    }

    pub fn verify_credentials(&self, username: &str, password: &str) -> bool {
        constant_time_eq(username.as_bytes(), self.username.as_bytes())
            & constant_time_eq(password.as_bytes(), self.password.as_bytes())
    }
}

pub struct SessionStore {
    path: Option<PathBuf>,
    inner: Mutex<SessionState>,
}

struct SessionState {
    salt: [u8; SALT_BYTES],
    fingerprint: String,
    sessions: HashMap<String, u64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionFile {
    version: u32,
    /// 十六进制盐；与 `credentials` 一起决定「凭据是否变过」。
    #[serde(default)]
    salt: String,
    credentials: String,
    sessions: Vec<SessionEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionEntry {
    token: String,
    expires_at: u64,
}

impl Default for SessionStore {
    fn default() -> Self {
        let salt = new_salt();
        Self {
            path: None,
            inner: Mutex::new(SessionState {
                salt,
                fingerprint: String::new(),
                sessions: HashMap::new(),
            }),
        }
    }
}

impl SessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn path_for(web_config_path: &Path) -> PathBuf {
        web_config_path.with_file_name(".autofilm_sessions.json")
    }

    pub fn load(path: Option<PathBuf>, auth: &AuthConfig) -> Self {
        let (salt, fingerprint, sessions) = match path.as_deref() {
            Some(path) => read_sessions(path, auth),
            None => {
                let salt = new_salt();
                (salt, auth.fingerprint(&salt), HashMap::new())
            }
        };
        Self {
            path,
            inner: Mutex::new(SessionState {
                salt,
                fingerprint,
                sessions,
            }),
        }
    }

    pub fn issue(&self) -> Option<String> {
        let mut inner = self.inner.lock().ok()?;
        let now = epoch_now();
        inner.sweep(now);

        if inner.sessions.len() >= MAX_SESSIONS
            && let Some(oldest) = inner
                .sessions
                .iter()
                .min_by_key(|(_, expires)| **expires)
                .map(|(token, _)| token.clone())
        {
            inner.sessions.remove(&oldest);
        }

        let token = new_token();
        inner
            .sessions
            .insert(token.clone(), now + SESSION_TTL.as_secs());
        self.persist(&inner);
        Some(token)
    }

    pub fn verify(&self, token: &str) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        let now = epoch_now();
        let Some(expires) = inner.sessions.get(token).copied() else {
            return false;
        };
        if expires <= now {
            inner.sessions.remove(token);
            self.persist(&inner);
            return false;
        }
        true
    }

    pub fn revoke(&self, token: &str) {
        if let Ok(mut inner) = self.inner.lock()
            && inner.sessions.remove(token).is_some()
        {
            self.persist(&inner);
        }
    }

    pub fn revoke_all_except(&self, keep: Option<&str>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner
                .sessions
                .retain(|token, _| Some(token.as_str()) == keep);
            self.persist(&inner);
        }
    }

    pub fn reset_for_credentials(&self, auth: &AuthConfig) {
        if let Ok(mut inner) = self.inner.lock() {
            let salt = new_salt();
            inner.salt = salt;
            inner.fingerprint = auth.fingerprint(&salt);
            inner.sessions.clear();
            self.persist(&inner);
        }
    }

    fn persist(&self, state: &SessionState) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        if let Err(err) = write_sessions(path, state) {
            warn!(
                path = %path.display(),
                error = %err,
                "写入会话文件失败，重启后需要重新登录"
            );
        }
    }
}

impl SessionState {
    fn sweep(&mut self, now: u64) {
        self.sessions.retain(|_, expires| *expires > now);
    }
}

impl AuthConfig {
    /// 凭据指纹：每机盐 + PBKDF2-HMAC-SHA256。
    ///
    /// 会话文件里存的是这个值而不是明文密码；用慢速派生是为了让「文件外泄 +
    /// 弱口令」这条路径无法用字典在几分钟内还原出面板密码。
    fn fingerprint(&self, salt: &[u8; SALT_BYTES]) -> String {
        let mut secret = Vec::with_capacity(self.username.len() + 1 + self.password.len());
        secret.extend_from_slice(self.username.as_bytes());
        secret.push(0);
        secret.extend_from_slice(self.password.as_bytes());

        let mut out = [0u8; 32];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(CREDENTIAL_ITERATIONS).unwrap_or(NonZeroU32::MIN),
            salt,
            &secret,
            &mut out,
        );
        to_hex(&out)
    }
}

fn to_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn new_salt() -> [u8; SALT_BYTES] {
    rand::random()
}

fn parse_salt(text: &str) -> Option<[u8; SALT_BYTES]> {
    if text.len() != SALT_BYTES * 2 {
        return None;
    }
    let mut salt = [0u8; SALT_BYTES];
    for (index, chunk) in text.as_bytes().chunks_exact(2).enumerate() {
        let chunk = std::str::from_utf8(chunk).ok()?;
        salt[index] = u8::from_str_radix(chunk, 16).ok()?;
    }
    Some(salt)
}

fn epoch_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// 读出会话文件；任何一项不匹配都返回「空会话 + 新盐」，不会把旧会话当作有效。
fn read_sessions(
    path: &Path,
    auth: &AuthConfig,
) -> ([u8; SALT_BYTES], String, HashMap<String, u64>) {
    let fresh = || {
        let salt = new_salt();
        (salt, auth.fingerprint(&salt), HashMap::new())
    };

    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return fresh(),
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "读取会话文件失败，本次需要重新登录"
            );
            return fresh();
        }
    };

    let Ok(file) = serde_json::from_str::<SessionFile>(&content) else {
        warn!(path = %path.display(), "会话文件格式无效，已忽略并需要重新登录");
        return fresh();
    };

    if file.version != SESSION_FILE_VERSION {
        warn!(
            path = %path.display(),
            version = file.version,
            "会话文件版本不符（已升级凭据指纹算法），需要重新登录"
        );
        return fresh();
    }

    let Some(salt) = parse_salt(&file.salt) else {
        warn!(path = %path.display(), "会话文件缺少有效盐，已忽略并需要重新登录");
        return fresh();
    };
    let fingerprint = auth.fingerprint(&salt);
    if file.credentials != fingerprint {
        return (salt, fingerprint, HashMap::new());
    }

    let now = epoch_now();
    let sessions = file
        .sessions
        .into_iter()
        .filter(|entry| entry.expires_at > now && !entry.token.is_empty())
        .map(|entry| (entry.token, entry.expires_at))
        .collect();
    (salt, fingerprint, sessions)
}

fn write_sessions(path: &Path, state: &SessionState) -> std::io::Result<()> {
    let file = SessionFile {
        version: SESSION_FILE_VERSION,
        salt: to_hex(&state.salt),
        credentials: state.fingerprint.clone(),
        sessions: state
            .sessions
            .iter()
            .map(|(token, expires_at)| SessionEntry {
                token: token.clone(),
                expires_at: *expires_at,
            })
            .collect(),
    };
    let json = serde_json::to_vec(&file).map_err(std::io::Error::other)?;

    let temp = temp_path(path);
    write_private_file(&temp, &json)?;
    std::fs::rename(&temp, path)
}

fn new_token() -> String {
    let bytes: [u8; 32] = rand::random();
    to_hex(&bytes)
}

/// 同时接受明文与 `__Host-` 两种会话 Cookie 名。
///
/// 切换 `web.https` 会改变下发的名字；读取端两种都认，避免「改配置后旧会话
/// 立刻失效」这种非预期掉线（安全属性仍由写入端决定）。
pub fn session_from_cookie(header: Option<&str>) -> Option<&str> {
    let header = header?;
    let mut found = None;
    for pair in header.split(';') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name != SESSION_COOKIE && name != HOST_SESSION_COOKIE {
            continue;
        }
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        // 两种名字同时出现时以 `__Host-` 为准（更严格的那一个）。
        if name == HOST_SESSION_COOKIE {
            return Some(value);
        }
        found = Some(value);
    }
    found
}

/// 把不可信文本收敛成可安全写入单行日志的字段。
pub fn sanitize_log_field(text: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max_bytes));
    for ch in text.chars() {
        if out.len() >= max_bytes {
            break;
        }
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

pub struct LoginGuard {
    inner: Mutex<GuardState>,
}

#[derive(Debug)]
struct GuardState {
    attempts: HashMap<String, Attempt>,
    last_sweep: Instant,
}

#[derive(Debug, Default)]
struct Attempt {
    failures: u32,
    first_failure: Option<Instant>,
    locked_until: Option<Instant>,
}

impl Default for LoginGuard {
    fn default() -> Self {
        Self {
            inner: Mutex::new(GuardState {
                attempts: HashMap::new(),
                last_sweep: Instant::now(),
            }),
        }
    }
}

impl LoginGuard {
    pub fn locked_remaining(&self, key: &str) -> Option<u64> {
        let mut inner = self.inner.lock().ok()?;
        let locked_until = inner.attempts.get(key).and_then(|entry| entry.locked_until);
        let Some(until) = locked_until else {
            return None;
        };

        let now = Instant::now();
        if until > now {
            return Some(until.saturating_duration_since(now).as_secs().max(1));
        }

        inner.attempts.remove(key);
        None
    }

    pub fn register_failure(&self, key: &str) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        let now = Instant::now();
        inner.sweep(now);

        // 表满时必须淘汰一条再记新来源，绝不能「忽略」——忽略等于对新来源永久
        // 放弃计数，换着地址打就再也不会被锁定。
        if inner.attempts.len() >= MAX_TRACKED_SOURCES && !inner.attempts.contains_key(key) {
            let victim = inner
                .attempts
                .iter()
                .min_by_key(|(_, entry)| entry.first_failure)
                .map(|(source, _)| source.clone());
            if let Some(victim) = victim {
                inner.attempts.remove(&victim);
            } else {
                return;
            }
        }

        let entry = inner.attempts.entry(key.to_string()).or_default();

        let expired = entry
            .first_failure
            .is_none_or(|first| now.saturating_duration_since(first) > FAILURE_WINDOW);
        if expired {
            entry.first_failure = Some(now);
            entry.failures = 0;
        }

        entry.failures += 1;
        if entry.failures >= MAX_FAILURES {
            entry.failures = 0;
            entry.first_failure = Some(now);
            entry.locked_until = Some(now + LOCKOUT);
        }
    }

    pub fn reset(&self, key: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.attempts.remove(key);
        }
    }
}

impl GuardState {
    fn sweep(&mut self, now: Instant) {
        let due = now.saturating_duration_since(self.last_sweep) >= SWEEP_INTERVAL;
        let full = self.attempts.len() >= MAX_TRACKED_SOURCES;
        if !due && !full {
            return;
        }

        self.last_sweep = now;
        self.attempts.retain(|_, entry| match entry.locked_until {
            Some(until) => until > now,
            None => entry
                .first_failure
                .is_some_and(|first| now.saturating_duration_since(first) <= FAILURE_WINDOW),
        });
    }
}

/// 先各自摘要成定长再比较：长度差异不会再通过「提前返回」泄露出去，
/// 同时对超长输入也保持常数级工作量（不会因为密码很长而逐字节线性变慢）。
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let left = ring::digest::digest(&ring::digest::SHA256, left);
    let right = ring::digest::digest(&ring::digest::SHA256, right);

    let mut diff = 0u8;
    for (a, b) in left.as_ref().iter().zip(right.as_ref().iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basic(username: &str, password: &str) -> String {
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
        format!("Basic {encoded}")
    }

    #[test]
    fn accepts_matching_credentials() {
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string());
        assert!(auth.enabled());
        assert!(auth.verify(Some(&basic("admin", "secret"))));
    }

    #[test]
    fn rejects_wrong_scheme_and_credentials() {
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string());
        assert!(!auth.verify(Some(&basic("admin", "wrong"))));
        assert!(!auth.verify(Some(&basic("root", "secret"))));
        assert!(!auth.verify(Some("Bearer token")));
        assert!(!auth.verify(Some("Basic not-base64!!")));
        assert!(!auth.verify(None));
    }

    #[test]
    fn locks_source_after_repeated_failures() {
        let guard = LoginGuard::default();
        for _ in 0..MAX_FAILURES {
            guard.register_failure("127.0.0.1");
        }

        assert!(guard.locked_remaining("127.0.0.1").is_some());
        guard.reset("127.0.0.1");
        assert!(guard.locked_remaining("127.0.0.1").is_none());
    }

    #[test]
    fn sweep_drops_stale_sources_but_keeps_active_locks() {
        let now = Instant::now();
        let mut state = GuardState {
            attempts: HashMap::from([
                (
                    "stale".to_string(),
                    Attempt {
                        failures: 1,
                        first_failure: Some(now),
                        locked_until: None,
                    },
                ),
                (
                    "locked".to_string(),
                    Attempt {
                        failures: 8,
                        first_failure: Some(now),
                        locked_until: Some(now + LOCKOUT + SWEEP_INTERVAL + FAILURE_WINDOW),
                    },
                ),
            ]),
            last_sweep: now,
        };

        let later = now + SWEEP_INTERVAL + FAILURE_WINDOW + Duration::from_secs(1);
        state.sweep(later);

        assert!(
            !state.attempts.contains_key("stale"),
            "过期的失败记录应当被清理"
        );
        assert!(state.attempts.contains_key("locked"));
    }

    #[test]
    fn accepts_matching_plain_credentials() {
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string());
        assert!(auth.verify_credentials("admin", "secret"));
        assert!(!auth.verify_credentials("admin", "Secret"));
        assert!(!auth.verify_credentials("", "secret"));
    }

    #[test]
    fn session_lifecycle_and_revocation() {
        let sessions = SessionStore::new();
        let token = sessions.issue().expect("应能签发会话");
        assert_eq!(token.len(), 64, "token 应当是 32 字节的十六进制");
        assert!(sessions.verify(&token));

        let other = sessions.issue().expect("应能签发第二个会话");
        assert_ne!(token, other);
        sessions.revoke(&other);
        assert!(!sessions.verify(&other));
        assert!(sessions.verify(&token));

        let spare = sessions.issue().expect("应能签发第三个会话");
        sessions.revoke_all_except(Some(&token));
        assert!(sessions.verify(&token));
        assert!(!sessions.verify(&spare));

        sessions.revoke(&token);
        assert!(!sessions.verify(&token));
        assert!(!sessions.verify("不存在的 token"));
    }

    #[test]
    fn expired_sessions_are_rejected() {
        let sessions = SessionStore::new();
        let token = sessions.issue().expect("应能签发会话");
        {
            let mut inner = sessions.inner.lock().unwrap();
            inner.sessions.insert(token.clone(), 1);
        }
        assert!(!sessions.verify(&token));
    }

    fn temp_session_path(name: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("系统时间应晚于 Unix 纪元")
            .as_nanos();
        std::env::temp_dir()
            .join(format!("autofilm-sessions-{name}-{unique}"))
            .join(".autofilm_sessions.json")
    }

    #[test]
    fn session_survives_restart_and_expires_with_credentials_change() {
        let path = temp_session_path("restart");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string());

        let token = {
            let store = SessionStore::load(Some(path.clone()), &auth);
            let token = store.issue().expect("应能签发会话");
            assert!(store.verify(&token));
            token
        };

        let reopened = SessionStore::load(Some(path.clone()), &auth);
        assert!(reopened.verify(&token), "重启后会话应保持有效");

        let changed = SessionStore::load(
            Some(path.clone()),
            &AuthConfig::new("admin".to_string(), "new-secret".to_string()),
        );
        assert!(!changed.verify(&token), "改密码后旧会话必须失效");

        let store = SessionStore::load(Some(path.clone()), &auth);
        store.reset_for_credentials(&AuthConfig::new("admin".to_string(), "next".to_string()));
        let reloaded = SessionStore::load(
            Some(path.clone()),
            &AuthConfig::new("admin".to_string(), "next".to_string()),
        );
        assert!(!reloaded.verify(&token));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn corrupted_or_expired_session_files_are_ignored() {
        let path = temp_session_path("broken");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string());

        std::fs::write(&path, "不是 JSON").unwrap();
        assert!(
            SessionStore::load(Some(path.clone()), &auth)
                .issue()
                .is_some(),
            "文件损坏时面板仍应能签发新会话"
        );

        let salt = new_salt();
        let expired = SessionFile {
            version: SESSION_FILE_VERSION,
            salt: to_hex(&salt),
            credentials: auth.fingerprint(&salt),
            sessions: vec![SessionEntry {
                token: "deadbeef".to_string(),
                expires_at: 1,
            }],
        };
        std::fs::write(&path, serde_json::to_vec(&expired).unwrap()).unwrap();
        assert!(!SessionStore::load(Some(path.clone()), &auth).verify("deadbeef"));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn legacy_session_file_without_salt_is_discarded() {
        let path = temp_session_path("legacy");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string());

        let legacy = serde_json::json!({
            "version": 1,
            "credentials": 42,
            "sessions": [{ "token": "old-token", "expires_at": u64::MAX }],
        });
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let store = SessionStore::load(Some(path.clone()), &auth);
        assert!(!store.verify("old-token"), "旧版会话必须作废");
        assert!(
            store.issue().is_some(),
            "作废旧会话后面板仍应能正常签发新会话"
        );

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn fingerprint_is_salted_and_slow_to_reverse() {
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string());
        let first = auth.fingerprint(&new_salt());
        let second = auth.fingerprint(&new_salt());
        assert_ne!(first, second, "不同盐必须得到不同指纹");
        assert_eq!(first.len(), 64, "摘要应是 32 字节十六进制");

        let fixed = [7u8; SALT_BYTES];
        assert_eq!(auth.fingerprint(&fixed), auth.fingerprint(&fixed));
        assert_ne!(
            auth.fingerprint(&fixed),
            AuthConfig::new("admin".to_string(), "secret2".to_string()).fingerprint(&fixed)
        );
    }

    #[test]
    fn client_key_only_trusts_configured_proxies() {
        let trusted = vec![Cidr::parse("172.18.0.0/16").unwrap()];
        let auth = AuthConfig::new("admin".to_string(), "secret".to_string())
            .with_security(trusted, false);

        // 单跳：代理直接把自己的客户端写在头里。
        assert_eq!(
            auth.client_key("172.18.0.2", Some("203.0.113.9")),
            "203.0.113.9"
        );
        // 多跳：从右往左走，遇到第一个不在可信表里的地址即停。
        assert_eq!(
            auth.client_key("172.18.0.2", Some("203.0.113.9, 10.0.0.1")),
            "10.0.0.1"
        );
        assert_eq!(
            auth.client_key("192.168.1.5", Some("1.2.3.4")),
            "192.168.1.5",
            "不可信对端伪造的转发头必须被忽略"
        );
        assert_eq!(
            auth.client_key("172.18.0.2", Some("1.2.3.4, not-an-ip")),
            "172.18.0.2",
            "链上出现非法地址时整条头作废"
        );

        let plain = AuthConfig::new("admin".to_string(), "secret".to_string());
        assert_eq!(
            plain.client_key("172.18.0.2", Some("1.2.3.4")),
            "172.18.0.2"
        );
    }

    #[test]
    fn source_table_never_fails_open() {
        let guard = LoginGuard::default();
        {
            let mut inner = guard.inner.lock().unwrap();
            for index in 0..MAX_TRACKED_SOURCES {
                inner.attempts.insert(
                    format!("10.0.0.{index}"),
                    Attempt {
                        failures: 1,
                        first_failure: Some(Instant::now()),
                        locked_until: None,
                    },
                );
            }
        }

        guard.register_failure("203.0.113.9");
        let inner = guard.inner.lock().unwrap();
        assert!(
            inner.attempts.contains_key("203.0.113.9"),
            "表满时也必须为新来源计数（不得静默丢弃）"
        );
        assert_eq!(
            inner.attempts.len(),
            MAX_TRACKED_SOURCES,
            "总数应被限制在上限"
        );
    }

    #[test]
    fn log_field_sanitizes_control_characters() {
        let cleaned = sanitize_log_field("admin\n伪造行\t结束", LOG_FIELD_MAX);
        assert!(
            !cleaned.contains('\n') && !cleaned.contains('\t'),
            "{cleaned:?}"
        );

        let long = "a".repeat(LOG_FIELD_MAX * 2);
        assert_eq!(
            sanitize_log_field(&long, LOG_FIELD_MAX).len(),
            LOG_FIELD_MAX
        );
    }

    #[test]
    fn parses_session_cookie_from_header() {
        assert_eq!(
            session_from_cookie(Some("other=1; autofilm_session=abc; extra=2")),
            Some("abc")
        );
        assert_eq!(
            session_from_cookie(Some("autofilm_session=abc")),
            Some("abc")
        );
        assert_eq!(session_from_cookie(Some("autofilm_session=")), None);
        assert_eq!(session_from_cookie(Some("other=1")), None);
        assert_eq!(session_from_cookie(None), None);
    }

    #[test]
    fn accepts_both_cookie_names_and_prefers_host_prefix() {
        assert_eq!(
            session_from_cookie(Some("__Host-autofilm_session=host-token")),
            Some("host-token")
        );
        assert_eq!(
            session_from_cookie(Some(
                "autofilm_session=plain; __Host-autofilm_session=host-token"
            )),
            Some("host-token"),
            "同名同时出现时以更严格的 __Host- 为准"
        );
    }
}
