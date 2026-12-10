use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Jellyfin,
    Emby,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    pub id: String,
    pub kind: Kind,
    pub base_url: String,
    pub api_key: String,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
}

fn default_timeout() -> u64 {
    30
}

pub fn is_safe_api_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_media_server_config() {
        let config: Config = serde_yaml_ng::from_str(
            r#"
id: 我的Jellyfin
kind: jellyfin
base_url: http://jellyfin:8096
api_key: secret
"#,
        )
        .unwrap();

        assert_eq!(config.kind, Kind::Jellyfin);
        assert_eq!(config.timeout, 30);
        assert!(config.user_id.is_none());
    }
}
