use std::{collections::HashSet, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::extensions::VIDEO_EXTS;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DownloadOption {
    #[serde(default)]
    pub enable: bool,
    #[serde(default)]
    pub subtitle: bool,
    #[serde(default)]
    pub image: bool,
    #[serde(default)]
    pub nfo: bool,
    #[serde(default, deserialize_with = "deserialize_exts")]
    pub other_ext: Vec<String>,
    #[serde(default = "default_download_concurrency")]
    pub concurrency: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SmartProtectionConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_protection_threshold")]
    pub threshold: usize,
    #[serde(default = "default_grace_scans")]
    pub grace_scans: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SyncConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub ignore: Option<String>,
    #[serde(default)]
    pub smart_protection: Option<SmartProtectionConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub cron: Option<String>,
    pub alist: String,
    pub source_dir: String,
    pub target_dir: PathBuf,
    #[serde(default)]
    pub flatten_mode: bool,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub dir_time_check: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GlobalConfig {
    #[serde(default, deserialize_with = "deserialize_exts")]
    pub strm_ext: Vec<String>,
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default)]
    pub download: DownloadOption,
    #[serde(default)]
    pub sync: Option<SyncConfig>,
}

impl GlobalConfig {
    pub fn strm_exts(&self) -> HashSet<String> {
        self.normalized_strm_ext().unwrap_or_else(|| {
            VIDEO_EXTS
                .iter()
                .map(|ext| (*ext).to_string())
                .collect::<HashSet<_>>()
        })
    }

    pub fn has_custom_strm_ext(&self) -> bool {
        self.normalized_strm_ext().is_some()
    }

    fn normalized_strm_ext(&self) -> Option<HashSet<String>> {
        let exts = normalize_exts(self.strm_ext.iter().map(String::as_str));
        (!exts.is_empty()).then(|| exts.into_iter().collect())
    }
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            strm_ext: Vec::new(),
            concurrency: default_concurrency(),
            download: DownloadOption::default(),
            sync: None,
        }
    }
}

fn default_concurrency() -> usize {
    50
}

fn default_download_concurrency() -> usize {
    5
}

fn default_protection_threshold() -> usize {
    100
}

fn default_grace_scans() -> usize {
    3
}

impl Default for DownloadOption {
    fn default() -> Self {
        Self {
            enable: false,
            subtitle: false,
            image: false,
            nfo: false,
            other_ext: Vec::new(),
            concurrency: default_download_concurrency(),
        }
    }
}

impl Default for SmartProtectionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold: default_protection_threshold(),
            grace_scans: default_grace_scans(),
        }
    }
}

fn deserialize_exts<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Exts {
        Empty(Option<String>),
        String(String),
        List(Vec<String>),
    }

    let exts = match Exts::deserialize(deserializer)? {
        Exts::Empty(None) => Vec::new(),
        Exts::Empty(Some(value)) | Exts::String(value) => normalize_exts(value.split(',')),
        Exts::List(values) => normalize_exts(values.iter().map(String::as_str)),
    };
    Ok(exts)
}

fn normalize_exts<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut exts = Vec::new();
    for value in values {
        let Some(ext) = normalize_ext(value) else {
            continue;
        };
        if seen.insert(ext.clone()) {
            exts.push(ext);
        }
    }
    exts
}

pub(super) fn normalize_ext(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches('.').trim();
    if value.is_empty() {
        return None;
    }
    Some(format!(".{}", value.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn global(yaml: &str) -> GlobalConfig {
        #[derive(Deserialize)]
        struct Root {
            alist2strm: GlobalConfig,
        }
        let root: Root = serde_yaml_ng::from_str(yaml).expect("global config should parse");
        root.alist2strm
    }

    #[test]
    fn missing_strm_ext_falls_back_to_default_video_exts() {
        let config = global("alist2strm:\n  concurrency: 10\n");
        assert!(!config.has_custom_strm_ext());
        let exts = config.strm_exts();
        assert_eq!(exts.len(), VIDEO_EXTS.len());
        for ext in VIDEO_EXTS {
            assert!(exts.contains(*ext), "默认后缀缺少 {ext}");
        }
        assert!(!exts.contains(".iso"), "ISO 需要显式配置才会生成 strm");
    }

    #[test]
    fn empty_strm_ext_falls_back_instead_of_disabling_output() {
        for yaml in [
            "alist2strm:\n  strm_ext: []\n",
            "alist2strm:\n  strm_ext:\n",
            "alist2strm:\n  strm_ext: \"\"\n",
            "alist2strm:\n  strm_ext: [\"\", '  ', \".\"]\n",
        ] {
            let config = global(yaml);
            assert!(!config.has_custom_strm_ext(), "`{yaml}` 不应算作自定义后缀");
            assert_eq!(config.strm_exts().len(), VIDEO_EXTS.len());
        }
    }

    #[test]
    fn strm_ext_normalizes_case_prefix_and_duplicates() {
        let config = global("alist2strm:\n  strm_ext: [ISO, '.iso', ' .Mkv ', 'mkv', '']\n");
        assert!(config.has_custom_strm_ext());
        assert_eq!(
            config.strm_ext,
            vec![".iso".to_string(), ".mkv".to_string()]
        );
        let exts = config.strm_exts();
        assert_eq!(exts.len(), 2);
        assert!(exts.contains(".iso") && exts.contains(".mkv"));
    }

    #[test]
    fn strm_ext_accepts_comma_separated_string() {
        let config = global("alist2strm:\n  strm_ext: iso, .TS, iso\n");
        assert_eq!(config.strm_ext, vec![".iso".to_string(), ".ts".to_string()]);
    }

    #[test]
    fn download_other_ext_is_normalized_and_deduped() {
        let download: DownloadOption =
            serde_yaml_ng::from_str("other_ext: ['.ZIP', 'zip', '']\n").expect("download option");
        assert_eq!(download.other_ext, vec![".zip".to_string()]);
    }
}
