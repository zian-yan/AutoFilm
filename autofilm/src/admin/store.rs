
use std::{
    fs,
    path::{Path, PathBuf},
    sync::RwLock,
    time::SystemTime,
};

use crate::{
    config::{Config, Result},
    web_config::WebConfig,
};

pub trait Persist: Clone {
    fn persist(&self, path: &Path) -> Result<()>;
}

impl Persist for Config {
    fn persist(&self, path: &Path) -> Result<()> {
        self.save(path)
    }
}

impl Persist for WebConfig {
    fn persist(&self, path: &Path) -> Result<()> {
        self.save(path)
    }
}

#[derive(Debug, Clone)]
pub struct Snapshot<T> {
    pub config: T,
    pub version: u64,
}

pub struct Store<T> {
    path: PathBuf,
    state: RwLock<State<T>>,
}

#[derive(Debug)]
struct State<T> {
    config: T,
    version: u64,
    applied_mtime: Option<SystemTime>,
}

impl<T: Persist> Store<T> {
    pub fn new(path: PathBuf, config: T) -> Self {
        let applied_mtime = file_mtime(&path);
        Self {
            path,
            state: RwLock::new(State {
                config,
                version: 1,
                applied_mtime,
            }),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn snapshot(&self) -> Snapshot<T> {
        let state = self.state.read().unwrap_or_else(|err| err.into_inner());
        Snapshot {
            config: state.config.clone(),
            version: state.version,
        }
    }

    pub fn with_config<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let state = self.state.read().unwrap_or_else(|err| err.into_inner());
        f(&state.config)
    }

    pub fn version(&self) -> u64 {
        self.state
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .version
    }

    pub fn apply(&self, config: T) -> Result<u64> {
        config.persist(&self.path)?;
        let mtime = file_mtime(&self.path);

        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        state.config = config;
        state.version += 1;
        state.applied_mtime = mtime;
        Ok(state.version)
    }

    pub fn adopt(&self, config: T) -> u64 {
        let mtime = file_mtime(&self.path);

        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        state.config = config;
        state.version += 1;
        state.applied_mtime = mtime;
        state.version
    }

    pub fn config_changed_on_disk(&self) -> bool {
        let current = file_mtime(&self.path);
        let applied = self
            .state
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .applied_mtime;

        match (current, applied) {
            (Some(current), Some(applied)) => current > applied,
            (Some(_), None) => true,
            _ => false,
        }
    }

    pub fn mark_seen(&self) {
        let mtime = file_mtime(&self.path);
        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        state.applied_mtime = mtime;
    }
}

pub type ConfigStore = Store<Config>;

pub type WebStore = Store<WebConfig>;

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "autofilm-store-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time should be after unix epoch")
                .as_nanos()
        ))
    }

    #[test]
    fn stores_are_isolated_from_each_other() {
        let dir = temp_dir("isolated");
        let config_path = dir.join("config.yaml");
        let web_path = dir.join("web.yaml");

        let business = ConfigStore::new(config_path.clone(), Config::default());
        let web = WebStore::new(web_path.clone(), WebConfig::default());

        let business_version = business.apply(Config::default()).expect("business save");
        assert_eq!(business_version, 2);
        assert_eq!(web.version(), 1, "保存业务配置不应刷新面板配置版本");
        assert!(config_path.exists());
        assert!(!web_path.exists(), "保存业务配置不应创建 web.yaml");

        let web_version = web
            .apply(WebConfig {
                enable: true,
                ..WebConfig::default()
            })
            .expect("web save");
        assert_eq!(web_version, 2);
        assert_eq!(business.version(), 2, "保存面板配置不应刷新业务配置版本");
        assert!(web_path.exists());

        let web_text = fs::read_to_string(&web_path).expect("web.yaml should exist");
        assert!(web_text.contains("enable: true"));
        assert!(
            !web_text.contains("alist"),
            "web.yaml 不应包含任何业务字段:\n{web_text}"
        );

        let config_text = fs::read_to_string(&config_path).expect("config.yaml should exist");
        assert!(
            !config_text.contains("listen"),
            "config.yaml 不应包含面板字段:\n{config_text}"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn adopt_updates_memory_without_writing() {
        let dir = temp_dir("adopt");
        let web_path = dir.join("web.yaml");
        let store = WebStore::new(web_path.clone(), WebConfig::default());

        let version = store.adopt(WebConfig {
            listen: "127.0.0.1:9999".to_string(),
            ..WebConfig::default()
        });

        assert_eq!(version, 2);
        assert_eq!(store.snapshot().config.listen, "127.0.0.1:9999");
        assert!(!web_path.exists(), "adopt 不应回写文件");

        fs::remove_dir_all(&dir).ok();
    }
}
