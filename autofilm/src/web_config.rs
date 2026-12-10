use std::{fs, net::SocketAddr, path::Path};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    admin::netmask::Cidr,
    config::{Result, ValidationIssue, save_atomic, write_skeleton},
};

const DEFAULT_WEB_SKELETON: &str = "\
# AutoFilm Web 管理面板配置（web.yaml）
#
# 与业务配置 config.yaml 完全独立：本文件只管面板自身的监听地址与认证，
# 面板保存业务配置时不会重写本文件，反之亦然。
#
# 本文件允许为空，缺省值等价于下面这份内容。

# 是否启用面板；启用后可在浏览器里增删改业务配置并热重载。
enable: false
# 监听地址，必须是 ip:port；监听非回环地址时必须设置密码，否则进程拒绝启动。
listen: 127.0.0.1:8080
# 登录页用户名（设置密码时必填）。
username: \"\"
# 登录页密码；留空表示不启用登录页，此时只允许监听回环地址。
password: \"\"
# 置为 true 并保存，可把上面的 password 清空（等价关闭登录页，仅允许回环监听）。
password_clear: false
# 可信反向代理网段（CIDR 或单个 IP），只有来自这些地址的请求才会读取
# X-Forwarded-For / X-Forwarded-Proto；留空表示不信任任何转发头。
trusted_proxies: []
# 面板是否通过 HTTPS 对外提供；开启后 Cookie 带 Secure 与 __Host- 前缀，并下发 HSTS。
https: false
# 是否监听配置文件的外部改动并自动热重载（2 秒轮询，同时监听 config.yaml 与 web.yaml）。
watch_file: true
";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WebConfig {
    #[serde(default)]
    pub enable: bool,
    #[serde(default = "default_web_listen")]
    pub listen: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    /// 显式清空密码（等价关闭登录页）。仅用于「有密码 → 无密码」这一条路径，
    /// 因为面板拿不到真实密码，无法区分「留空表示不修改」与「留空表示清空」。
    #[serde(default)]
    pub password_clear: bool,
    /// 可信反向代理网段；只有来自这些地址的请求才采信转发头。
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    /// 面板是否经 HTTPS 对外提供服务；Cookie 安全属性据此决定，不再由请求头决定。
    #[serde(default)]
    pub https: bool,
    #[serde(default = "default_watch_file")]
    pub watch_file: bool,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            enable: false,
            listen: default_web_listen(),
            username: String::new(),
            password: String::new(),
            password_clear: false,
            trusted_proxies: Vec::new(),
            https: false,
            watch_file: default_watch_file(),
        }
    }
}

impl WebConfig {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if let Err(err) = write_skeleton(path, DEFAULT_WEB_SKELETON) {
                    warn!(
                        path = %path.display(),
                        error = %err,
                        "面板配置不存在且无法创建骨架文件，将使用内置默认值"
                    );
                }
                return Ok(Self::default());
            }
            Err(err) => return Err(crate::config::Error::Read(err)),
        };

        Self::from_yaml(&content)
    }

    pub fn from_yaml(text: &str) -> Result<Self> {
        if crate::config::is_blank_yaml(text) {
            return Ok(Self::default());
        }

        let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(text)?;
        let parsed: Option<WebConfig> = serde_yaml_ng::from_value(value)?;
        Ok(parsed.unwrap_or_default())
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        save_atomic(path, self).map_err(crate::config::Error::Write)
    }

    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        if !self.enable {
            return issues;
        }

        match self.listen.parse::<SocketAddr>() {
            Ok(addr) => {
                if self.password.is_empty() && !addr.ip().is_loopback() {
                    issues.push(ValidationIssue::new(
                        "web.password",
                        "监听非回环地址时必须设置访问密码",
                    ));
                }
            }
            Err(_) => issues.push(ValidationIssue::new(
                "web.listen",
                "监听地址需为 ip:port 形式，例如 127.0.0.1:8080",
            )),
        }

        if !self.password.is_empty() && self.username.trim().is_empty() {
            issues.push(ValidationIssue::new(
                "web.username",
                "设置密码时必须填写用户名",
            ));
        }

        if self.password_clear && !self.password.is_empty() {
            issues.push(ValidationIssue::new(
                "web.password_clear",
                "不能同时设置新密码并要求清空密码；请去掉其中一项",
            ));
        }

        if let Err((_, raw)) = Cidr::parse_all(self.trusted_proxies.iter().map(String::as_str)) {
            issues.push(ValidationIssue::new(
                "web.trusted_proxies",
                format!("「{raw}」不是合法的 IP 或 CIDR 网段，例如 172.18.0.0/16"),
            ));
        }

        issues
    }

    /// 可信反向代理网段；非法条目在校验阶段已被挡住，这里再失败即视为不可信。
    pub fn trusted_cidrs(&self) -> Vec<Cidr> {
        Cidr::parse_all(self.trusted_proxies.iter().map(String::as_str)).unwrap_or_default()
    }

    /// 是否允许面板被非回环地址访问；未设密码时只允许回环。
    pub fn requires_password_for(&self, listen: &str) -> bool {
        listen
            .parse::<SocketAddr>()
            .map(|addr| !addr.ip().is_loopback())
            .unwrap_or(true)
    }

    pub fn realtime_notes(&self, next: &WebConfig) -> Vec<String> {
        let mut notes = Vec::new();
        if self.enable != next.enable {
            notes.push(format!(
                "Web 面板已{}，立即生效",
                if next.enable { "启用" } else { "关闭" }
            ));
        }
        if self.listen != next.listen {
            notes.push(format!(
                "面板监听地址已切换为 {}，请改用新地址访问",
                next.listen
            ));
        }
        if self.username != next.username || self.password != next.password {
            notes.push("面板认证信息已立即生效，所有登录会话需重新登录".to_string());
        }
        if next.password_clear && self.password != next.password {
            notes.push("面板访问密码已清空，登录页已关闭；仅允许回环地址访问".to_string());
        }
        if self.https != next.https {
            notes.push(format!(
                "面板 HTTPS 声明已{}，Cookie 安全属性与登录会话随之下发，请重新登录",
                if next.https { "开启" } else { "关闭" }
            ));
        }
        if self.trusted_proxies != next.trusted_proxies {
            notes.push("可信代理网段已更新，客户端地址与登录锁定按新名单解析".to_string());
        }
        if self.watch_file != next.watch_file {
            notes.push(format!(
                "配置文件监听已{}，立即生效",
                if next.watch_file { "开启" } else { "关闭" }
            ));
        }
        notes
    }

    pub fn masked(&self) -> Self {
        let mut masked = self.clone();
        masked.password = String::new();
        masked
    }
}

fn default_web_listen() -> String {
    "127.0.0.1:8080".to_string()
}

fn default_watch_file() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;
    use crate::config::{backup_path, temp_path};

    const EXAMPLE: &str = include_str!("../config/web.example.yaml");

    fn temp_web_path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "autofilm-web-{name}-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system time should be after unix epoch")
                    .as_nanos()
            ))
            .join("web.yaml")
    }

    #[test]
    fn defaults_when_absent() {
        for text in ["", "null", "# 注释\n"] {
            let web = WebConfig::from_yaml(text).unwrap();
            assert!(!web.enable);
            assert_eq!(web.listen, "127.0.0.1:8080");
            assert!(web.password.is_empty());
            assert!(web.watch_file);
        }
    }

    #[test]
    fn missing_file_yields_defaults() {
        let path = temp_web_path("missing");
        let web = WebConfig::load(&path).expect("missing web config should not fail");
        assert!(!web.enable);
        assert!(path.exists(), "skeleton should be written");
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn example_file_matches_defaults() {
        let web = WebConfig::from_yaml(EXAMPLE).expect("example should parse");
        let default = WebConfig::default();
        assert_eq!(web.enable, default.enable);
        assert_eq!(web.listen, default.listen);
        assert_eq!(web.password, default.password);
        assert_eq!(web.watch_file, default.watch_file);
        assert_eq!(web.username, "admin");
    }

    #[test]
    fn skeleton_matches_defaults() {
        let seeded = WebConfig::from_yaml(DEFAULT_WEB_SKELETON).expect("skeleton should parse");
        let default = WebConfig::default();

        assert_eq!(seeded.enable, default.enable);
        assert_eq!(seeded.listen, default.listen);
        assert_eq!(seeded.username, default.username);
        assert_eq!(seeded.password, default.password);
        assert_eq!(seeded.watch_file, default.watch_file);
    }

    #[test]
    fn rejects_public_listen_without_password() {
        let web = WebConfig {
            enable: true,
            listen: "0.0.0.0:8080".to_string(),
            ..WebConfig::default()
        };
        let issues = web.validate();
        assert!(
            issues.iter().any(|issue| issue.field == "web.password"),
            "expected password guard: {issues:?}"
        );
    }

    #[test]
    fn skips_validation_when_disabled() {
        let web = WebConfig {
            enable: false,
            listen: "not-an-addr".to_string(),
            ..WebConfig::default()
        };
        assert!(web.validate().is_empty());
    }

    #[test]
    fn rejects_invalid_trusted_proxies_and_clear_conflict() {
        let web = WebConfig {
            enable: true,
            listen: "127.0.0.1:8080".to_string(),
            password: "secret".to_string(),
            trusted_proxies: vec!["172.18.0.0/16".to_string(), "not-a-network".to_string()],
            password_clear: true,
            ..WebConfig::default()
        };

        let issues = web.validate();
        let fields: Vec<&str> = issues.iter().map(|item| item.field.as_str()).collect();
        assert!(fields.contains(&"web.trusted_proxies"), "{issues:?}");
        assert!(fields.contains(&"web.password_clear"), "{issues:?}");

        let ok = WebConfig {
            username: "admin".to_string(),
            trusted_proxies: vec!["172.18.0.0/16".to_string(), "fd00::/8".to_string()],
            password_clear: false,
            ..web.clone()
        };
        assert_eq!(ok.trusted_cidrs().len(), 2);
        assert!(ok.validate().is_empty(), "{:?}", ok.validate());
    }

    #[test]
    fn new_fields_default_to_safe_values() {
        let parsed = WebConfig::from_yaml("enable: true\nlisten: 127.0.0.1:8080\npassword: s\n")
            .expect("旧版 web.yaml 应能继续解析");
        assert!(!parsed.password_clear, "缺省不得清空密码");
        assert!(parsed.trusted_proxies.is_empty(), "缺省不信任任何转发头");
        assert!(!parsed.https, "缺省按 HTTP 处理");
    }

    #[test]
    fn saves_and_reloads() {
        let path = temp_web_path("save");
        let web = WebConfig {
            enable: true,
            listen: "127.0.0.1:9000".to_string(),
            username: "admin".to_string(),
            password: "secret".to_string(),
            watch_file: false,
            ..WebConfig::default()
        };
        web.save(&path).unwrap();
        web.save(&path).unwrap();
        assert!(backup_path(&path).exists());

        let reloaded = WebConfig::load(&path).unwrap();
        assert!(reloaded.enable);
        assert_eq!(reloaded.listen, "127.0.0.1:9000");
        assert_eq!(reloaded.password, "secret");
        assert!(!reloaded.watch_file);

        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn realtime_notes_list_changed_fields() {
        let before = WebConfig::default();
        let after = WebConfig {
            enable: true,
            listen: "0.0.0.0:8080".to_string(),
            ..before.clone()
        };
        let notes = before.realtime_notes(&after);
        assert_eq!(notes.len(), 2, "应当只报告改动过的两项: {notes:?}");
        assert!(notes.iter().all(|note| !note.contains("重启")));
        assert!(before.realtime_notes(&before).is_empty());
    }

    #[test]
    fn temp_and_backup_paths_are_siblings() {
        let path = PathBuf::from("/tmp/config/web.yaml");
        assert_eq!(temp_path(&path), PathBuf::from("/tmp/config/web.yaml.tmp"));
        assert_eq!(
            backup_path(&path),
            PathBuf::from("/tmp/config/web.yaml.bak")
        );
    }
}
