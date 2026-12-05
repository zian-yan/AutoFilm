use std::{collections::HashMap, sync::OnceLock};

pub const INDEX_HTML: &str = include_str!("assets/index.html");
pub const APP_CSS: &str = include_str!("assets/app.css");
pub const APP_JS: &str = include_str!("assets/app.js");

pub const THEME_JS: &str = include_str!("assets/theme.js");

pub const FAVICON_ICO: &[u8] = include_bytes!("assets/favicon.ico");

pub const LOGIN_HTML: &str = include_str!("assets/login.html");
pub const LOGIN_CSS: &str = include_str!("assets/login.css");
pub const LOGIN_JS: &str = include_str!("assets/login.js");

const APP_JS_NAME: &str = "app.js";
const APP_CSS_NAME: &str = "app.css";
const INDEX_HTML_NAME: &str = "index.html";
const THEME_JS_NAME: &str = "theme.js";
const FAVICON_NAME: &str = "favicon.ico";
const LOGIN_HTML_NAME: &str = "login.html";
const LOGIN_CSS_NAME: &str = "login.css";
const LOGIN_JS_NAME: &str = "login.js";

/// 静态资源的强 ETag（首次访问时计算，之后复用同一次哈希结果）。
pub fn etag(name: &str) -> &'static str {
    static ETAGS: OnceLock<HashMap<&'static str, String>> = OnceLock::new();
    let etags = ETAGS.get_or_init(|| {
        let mut map = HashMap::new();
        map.insert(APP_JS_NAME, fingerprint(APP_JS.as_bytes()));
        map.insert(APP_CSS_NAME, fingerprint(APP_CSS.as_bytes()));
        map.insert(INDEX_HTML_NAME, fingerprint(INDEX_HTML.as_bytes()));
        map.insert(THEME_JS_NAME, fingerprint(THEME_JS.as_bytes()));
        map.insert(FAVICON_NAME, fingerprint(FAVICON_ICO));
        map.insert(LOGIN_HTML_NAME, fingerprint(LOGIN_HTML.as_bytes()));
        map.insert(LOGIN_CSS_NAME, fingerprint(LOGIN_CSS.as_bytes()));
        map.insert(LOGIN_JS_NAME, fingerprint(LOGIN_JS.as_bytes()));
        map
    });

    etags.get(name).map(String::as_str).unwrap_or("")
}

/// FNV-1a 64 位指纹，避免为静态资源引入额外的哈希依赖。
fn fingerprint(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("\"{hash:x}-{}\"", bytes.len())
}
