use std::{collections::HashMap, sync::OnceLock};

// 面板前端产物由 assets/build.mjs（esbuild）生成并**提交**到 assets/dist/：
// 这样 cargo build / Dockerfile / 发布流水线都不需要 Node，只有改前端源码时
// 才需要在该目录执行 `npm install && npm run build`（CI 会校验 dist 是否为最新）。
pub const INDEX_HTML: &str = include_str!("assets/index.html");
pub const APP_CSS: &str = include_str!("assets/dist/app.css");
pub const APP_JS: &str = include_str!("assets/dist/app.js");

pub const THEME_JS: &str = include_str!("assets/theme.js");

pub const FAVICON_ICO: &[u8] = include_bytes!("assets/favicon.ico");

pub const LOGIN_HTML: &str = include_str!("assets/login.html");
pub const LOGIN_CSS: &str = include_str!("assets/dist/login.css");
pub const LOGIN_JS: &str = include_str!("assets/dist/login.js");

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

/// 静态资源的预压缩字节：首次访问时压缩一次并缓存，之后所有请求直接复用。
///
/// 不这么做的话，每个新会话打开面板都要把 150KB 的 app.js 现场压一遍，
/// 压缩开销落在首屏关键路径上。
pub fn gzip(name: &str) -> Option<&'static [u8]> {
    static GZIP: OnceLock<HashMap<&'static str, Vec<u8>>> = OnceLock::new();
    let compressed = GZIP.get_or_init(|| {
        let mut map = HashMap::new();
        for (asset, bytes) in [
            (APP_JS_NAME, APP_JS.as_bytes()),
            (APP_CSS_NAME, APP_CSS.as_bytes()),
            (INDEX_HTML_NAME, INDEX_HTML.as_bytes()),
            (THEME_JS_NAME, THEME_JS.as_bytes()),
            (LOGIN_HTML_NAME, LOGIN_HTML.as_bytes()),
            (LOGIN_CSS_NAME, LOGIN_CSS.as_bytes()),
            (LOGIN_JS_NAME, LOGIN_JS.as_bytes()),
        ] {
            // 小文件现压和缓存的收益都不明显，跳过以省内存。
            if bytes.len() < 2048 {
                continue;
            }
            if let Some(packed) = super::http::gzip_bytes(bytes) {
                map.insert(asset, packed);
            }
        }
        map
    });

    compressed.get(name).map(Vec::as_slice)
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
