use std::{
    collections::HashMap,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::Engine;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::config::{temp_path, write_private_file};

pub const SESSION_COOKIE: &str = "autofilm_session";
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_SESSIONS: usize = 128;
const SESSION_FILE_VERSION: u32 = 1;

const MAX_FAILURES: u32 = 8;
const LOCKOUT: Duration = Duration::from_secs(60);
const FAILURE_WINDOW: Duration = Duration::from_secs(300);
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const MAX_TRACKED_SOURCES: usize = 4096;

pub struct AuthConfig {
    username: String,
    password: String,
}

impl AuthConfig {
    pub fn new(username: String, password: String) -> Self {
        Self { username, password }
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
    fingerprint: u64,
    sessions: HashMap<String, u64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionFile {
    version: u32,
    credentials: u64,
    sessions: Vec<SessionEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionEntry {
    token: String,
    expires_at: u64,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self {
            path: None,
            inner: Mutex::new(SessionState {
                fingerprint: 0,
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
        let fingerprint = auth.fingerprint();
        let sessions = path
            .as_deref()
            .map(|path| read_sessions(path, fingerprint))
            .unwrap_or_default();
        Self {
            path,
            inner: Mutex::new(SessionState {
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
            inner.fingerprint = auth.fingerprint();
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
    fn fingerprint(&self) -> u64 {
        fnv1a(&self.username, &self.password)
    }
}

fn fnv1a(username: &str, password: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in username.bytes().chain([0]).chain(password.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn epoch_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

fn read_sessions(path: &Path, fingerprint: u64) -> HashMap<String, u64> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "读取会话文件失败，本次需要重新登录"
            );
            return HashMap::new();
        }
    };

    let Ok(file) = serde_json::from_str::<SessionFile>(&content) else {
        warn!(path = %path.display(), "会话文件格式无效，已忽略并需要重新登录");
        return HashMap::new();
    };

    if file.version != SESSION_FILE_VERSION || file.credentials != fingerprint {
        return HashMap::new();
    }

    let now = epoch_now();
    file.sessions
        .into_iter()
        .filter(|entry| entry.expires_at > now && !entry.token.is_empty())
        .map(|entry| (entry.token, entry.expires_at))
        .collect()
}

fn write_sessions(path: &Path, state: &SessionState) -> std::io::Result<()> {
    let file = SessionFile {
        version: SESSION_FILE_VERSION,
        credentials: state.fingerprint,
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
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(token, "{byte:02x}");
    }
    token
}

pub fn session_from_cookie(header: Option<&str>) -> Option<&str> {
    let header = header?;
    for pair in header.split(';') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if name.trim() == SESSION_COOKIE {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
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

        if inner.attempts.len() >= MAX_TRACKED_SOURCES && !inner.attempts.contains_key(key) {
            return;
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

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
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

        let expired = SessionFile {
            version: SESSION_FILE_VERSION,
            credentials: auth.fingerprint(),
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
}
