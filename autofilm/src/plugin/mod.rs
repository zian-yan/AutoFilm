//! 插件框架。
//!
//! 插件与业务任务的区别：业务任务由调度器按 cron 反复执行，插件只在管理面板里
//! 由用户点击触发，对「已经生成好的文件」做一次性批量处理。
//!
//! 插件配置单独保存在 `config.yaml` 同目录的 `plugins.yaml`，既不写入
//! `config.yaml`（业务配置），也不写入 `web.yaml`（面板配置），三者互不覆盖。

pub mod strm_url_switch;

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tracing::warn;

use self::strm_url_switch::StrmUrlSwitchConfig;
use crate::{
    admin::Persist,
    config::{self, Result, ValidationIssue},
};

const DEFAULT_PLUGINS_SKELETON: &str = "\
# AutoFilm 插件配置（plugins.yaml）
#
# 与业务配置 config.yaml、面板配置 web.yaml 完全独立，只保存插件自身的设置，
# 由管理面板「插件」页保存。本文件允许为空，缺省值等价于下面的内容。

# Strm 地址切换插件
strm_url_switch:
  # 切换方向：lan = 公网地址 → 局域网地址；public = 局域网地址 → 公网地址
  direction: lan
  # 公网地址与局域网地址的映射规则，按顺序匹配；地址后面的路径与 ?sign= 查询串原样保留
  rules: []
  # 文件处理并发数（1-32）
  concurrency: 4
";

/// `plugins.yaml` 的根结构：按插件 key 分区，后续插件追加字段即可。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PluginsConfig {
    #[serde(default)]
    pub strm_url_switch: StrmUrlSwitchConfig,
}

impl PluginsConfig {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if let Err(err) = config::write_skeleton(path, DEFAULT_PLUGINS_SKELETON) {
                    warn!(
                        path = %path.display(),
                        error = %err,
                        "插件配置不存在且无法创建骨架文件，将使用内置默认值"
                    );
                }
                return Ok(Self::default());
            }
            Err(err) => return Err(config::Error::Read(err)),
        };

        Self::from_yaml(&content)
    }

    pub fn from_yaml(text: &str) -> Result<Self> {
        if config::is_blank_yaml(text) {
            return Ok(Self::default());
        }

        let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(text)?;
        let parsed: Option<Self> = serde_yaml_ng::from_value(value)?;
        Ok(parsed.unwrap_or_default())
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        config::save_atomic(path.as_ref(), self).map_err(config::Error::Write)
    }

    pub fn validate(&self) -> Vec<ValidationIssue> {
        self.strm_url_switch.validate()
    }
}

impl Persist for PluginsConfig {
    fn persist(&self, path: &Path) -> Result<()> {
        self.save(path)
    }
}

/// 插件的内存运行状态；报告只保留最近一次，页面刷新后仍能看到结果。
#[derive(Debug, Default)]
pub struct RuntimeState {
    pub running: bool,
    /// `run`（真实替换）或 `preview`（试运行）
    pub mode: Option<&'static str>,
    pub started_at: Option<String>,
    pub last: Option<strm_url_switch::RunReport>,
}

/// 插件配置文件的默认位置：与 `config.yaml` 同级。
pub fn default_path(config_path: &Path) -> PathBuf {
    let parent = config_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join("plugins.yaml")
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;
    use crate::plugin::strm_url_switch::Direction;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "autofilm-plugins-{name}-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system time should be after unix epoch")
                    .as_nanos()
            ))
            .join("plugins.yaml")
    }

    #[test]
    fn missing_file_yields_defaults_and_skeleton() {
        let path = temp_path("missing");
        let config = PluginsConfig::load(&path).expect("missing plugins config should not fail");
        assert_eq!(config.strm_url_switch.direction, Direction::Lan);
        assert!(config.strm_url_switch.rules.is_empty());
        assert!(path.exists(), "首次加载应写出带注释的骨架文件");
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn blank_yaml_falls_back_to_defaults() {
        for text in ["", "null", "# 注释\n"] {
            let config = PluginsConfig::from_yaml(text).expect("blank yaml");
            assert_eq!(config.strm_url_switch.concurrency, 4);
            assert!(config.strm_url_switch.rules.is_empty());
        }
    }

    #[test]
    fn saves_and_reloads() {
        let path = temp_path("roundtrip");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut config = PluginsConfig::default();
        config.strm_url_switch.direction = Direction::Public;
        config.strm_url_switch.concurrency = 8;
        config.strm_url_switch.rules = vec![crate::plugin::strm_url_switch::UrlRule {
            public_url: " https://pan.example.com/ ".to_string(),
            lan_url: "http://192.168.1.10:5244".to_string(),
        }];
        config.save(&path).expect("save plugins config");

        let reloaded = PluginsConfig::load(&path).unwrap();
        assert_eq!(reloaded.strm_url_switch.direction, Direction::Public);
        assert_eq!(reloaded.strm_url_switch.concurrency, 8);
        assert_eq!(reloaded.strm_url_switch.rules.len(), 1);
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
