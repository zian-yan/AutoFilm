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
    /// 与 `applied_mtime` 搭配用于判断「同一秒内被改过」：有些文件系统 mtime 只有 1s
    /// 粒度，原子重命名写入时两次保存可能落在同一秒，只看 mtime 会漏掉后一次。
    applied_size: Option<u64>,
}

impl<T: Persist> Store<T> {
    pub fn new(path: PathBuf, config: T) -> Self {
        let applied_mtime = file_mtime(&path);
        let applied_size = file_size(&path);
        Self {
            path,
            state: RwLock::new(State {
                config,
                version: 1,
                applied_mtime,
                applied_size,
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

    /// 无版本校验地写入（供启动/内部使用）。
    pub fn apply(&self, config: T) -> Result<u64> {
        let expected = self.version();
        self.apply_if_version(config, expected)
            .map_err(|err| match err {
                ApplyError::Write(message) => {
                    crate::config::Error::Write(std::io::Error::other(message))
                }
                // 刚读过版本，这之间只可能是并发写入；当作写失败返回，调用方会重试。
                ApplyError::Conflict(_) => {
                    crate::config::Error::Write(std::io::Error::other("配置版本已被并发修改"))
                }
            })
    }

    /// 版本比对与落盘在同一临界区内完成（compare-and-swap）。
    ///
    /// 之前版本校验放在 HTTP 线程、写入放在配置内核任务里，两个并发保存都能通过
    /// 校验，后到者静默覆盖先到者。这里把「读版本 → 写文件 → 推进版本」串起来，
    /// 保证同一份 base_version 只会成功一次。
    pub fn apply_if_version(
        &self,
        config: T,
        expected: u64,
    ) -> std::result::Result<u64, ApplyError> {
        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        if state.version != expected {
            return Err(ApplyError::Conflict(state.version));
        }

        config
            .persist(&self.path)
            .map_err(|err| ApplyError::Write(err.to_string()))?;
        let mtime = file_mtime(&self.path);
        let size = file_size(&self.path);

        state.config = config;
        state.version += 1;
        state.applied_mtime = mtime;
        state.applied_size = size;
        Ok(state.version)
    }

    pub fn adopt(&self, config: T) -> u64 {
        let mtime = file_mtime(&self.path);
        let size = file_size(&self.path);

        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        state.config = config;
        state.version += 1;
        state.applied_mtime = mtime;
        state.applied_size = size;
        state.version
    }

    /// 面板提交后若后续步骤失败，只撤销本次写入：版本和磁盘内容都没被别人改过才恢复。
    /// 返回 true 表示业务配置已经恢复到提交前的值；false 表示外部修改已被保留。
    pub fn rollback_if_unchanged(&self, written_version: u64, written: &T, previous: &T) -> bool
    where
        T: serde::Serialize,
    {
        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        if state.version != written_version
            || serde_json::to_value(&state.config).ok() != serde_json::to_value(written).ok()
        {
            return false;
        }
        if previous.persist(&self.path).is_err() {
            return false;
        }
        state.config = previous.clone();
        state.version += 1;
        state.applied_mtime = file_mtime(&self.path);
        state.applied_size = file_size(&self.path);
        true
    }

    /// 文件/手动重载失败时只回退内存，不覆盖用户已写入磁盘的配置；水位不动，监听会重试。
    pub fn restore_memory_if_unchanged(
        &self,
        written_version: u64,
        written: &T,
        previous: &T,
    ) -> bool
    where
        T: serde::Serialize,
    {
        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        if state.version != written_version
            || serde_json::to_value(&state.config).ok() != serde_json::to_value(written).ok()
        {
            return false;
        }
        state.config = previous.clone();
        state.version += 1;
        // 内存回退后必须让监听重新看到磁盘差异（否则会把未应用的修改永久吞掉）。
        state.applied_mtime = None;
        state.applied_size = None;
        true
    }

    pub fn config_changed_on_disk(&self) -> bool {
        let current_mtime = file_mtime(&self.path);
        let current_size = file_size(&self.path);
        let (applied_mtime, applied_size) = {
            let state = self.state.read().unwrap_or_else(|err| err.into_inner());
            (state.applied_mtime, state.applied_size)
        };

        match (current_mtime, applied_mtime) {
            // 时间前进或长度变化都算改过：同秒写入时只有长度能区分。
            (Some(current), Some(applied)) => current > applied || current_size != applied_size,
            (Some(_), None) => true,
            _ => false,
        }
    }

    pub fn mark_seen(&self) {
        let mtime = file_mtime(&self.path);
        let size = file_size(&self.path);
        let mut state = self.state.write().unwrap_or_else(|err| err.into_inner());
        state.applied_mtime = mtime;
        state.applied_size = size;
    }
}

pub type ConfigStore = Store<Config>;

pub type WebStore = Store<WebConfig>;

/// `apply_if_version` 的失败原因：版本冲突（409）与写盘失败（500）必须分开。
#[derive(Debug)]
pub enum ApplyError {
    Conflict(u64),
    Write(String),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(version) => write!(f, "配置版本不匹配（当前 {version}）"),
            Self::Write(message) => write!(f, "{message}"),
        }
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
}

fn file_size(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|meta| meta.len())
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
    fn apply_if_version_rejects_stale_writes() {
        let dir = temp_dir("cas");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let store = ConfigStore::new(path.clone(), Config::default());

        assert_eq!(store.version(), 1);
        let version = store
            .apply_if_version(Config::default(), 1)
            .expect("首次保存应成功");
        assert_eq!(version, 2);

        match store.apply_if_version(Config::default(), 1) {
            Err(ApplyError::Conflict(current)) => assert_eq!(current, 2),
            other => panic!("过期版本必须被拒绝，实际: {other:?}"),
        }
        assert_eq!(store.version(), 2, "被拒绝的保存不得推进版本号");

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

    #[test]
    fn same_mtime_with_different_length_counts_as_changed() {
        let dir = temp_dir("size");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        fs::write(&path, "alist: []\n").unwrap();
        let store = ConfigStore::new(path.clone(), Config::default());

        let stamp = fs::metadata(&path).unwrap().modified().unwrap();
        // 模拟「同一秒内第二次保存」：内容更长，但把 mtime 拨回原值。
        fs::write(&path, "alist: []\nscheduled: 1\n").unwrap();
        filetime::set_file_mtime(&path, filetime::FileTime::from_system_time(stamp)).unwrap();

        assert!(
            store.config_changed_on_disk(),
            "mtime 相同但长度变化时必须判定为已修改"
        );

        store.mark_seen();
        assert!(!store.config_changed_on_disk(), "mark_seen 后应回到已同步");

        fs::remove_dir_all(&dir).ok();
    }
}
