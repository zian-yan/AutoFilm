//! 首个插件：批量切换已生成 .strm 文件里的播放地址。
//!
//! 生效范围与规则（与面板说明保持一致）：
//!
//! - 只处理所选任务输出目录（`alist2strm_tasks[].target_dir`）**内部**的 `.strm` 文件，
//!   递归子目录；不跟随符号链接，避免越出输出目录。
//! - 只改写「内容以所选方向源地址开头」的 URL：地址前缀按主机边界匹配，路径与
//!   `?sign=` 查询串原样保留，所以不会误伤 `https://a.example.com.evil.com`。
//! - 已是目标地址的文件跳过（不改内容、不动修改时间），未匹配的文件保持原样。
//! - 写入使用同目录临时文件 + 原子重命名；失败文件保留原内容并计入报告。

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};

use chrono::{Local, SecondsFormat};
use serde::{Deserialize, Serialize};

use crate::config::ValidationIssue;

/// 单个 .strm 文件里最多保留多少条「改写样例」与失败明细，避免报告无限膨胀。
const SAMPLE_LIMIT: usize = 20;
/// 面板「已改写的文件」弹窗可浏览的明细上限，超出部分用 changes_truncated 标记。
const CHANGE_LOG_LIMIT: usize = 1000;
const FAILURE_LIMIT: usize = 50;
const ERROR_LIMIT: usize = 20;
const MAX_CONCURRENCY: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// 局域网地址 → 公网地址
    Public,
    /// 公网地址 → 局域网地址（默认）
    #[default]
    Lan,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Lan => "lan",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Public => "局域网 → 公网",
            Self::Lan => "公网 → 局域网",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct UrlRule {
    #[serde(default)]
    pub public_url: String,
    #[serde(default)]
    pub lan_url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StrmUrlSwitchConfig {
    #[serde(default)]
    pub direction: Direction,
    #[serde(default)]
    pub rules: Vec<UrlRule>,
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
}

impl Default for StrmUrlSwitchConfig {
    fn default() -> Self {
        Self {
            direction: Direction::Lan,
            rules: Vec::new(),
            concurrency: default_concurrency(),
        }
    }
}

fn default_concurrency() -> usize {
    4
}

impl StrmUrlSwitchConfig {
    /// 按当前方向展开出「源前缀 → 目标前缀」列表，跳过不完整的规则。
    pub fn pairs(&self) -> Vec<(String, String)> {
        self.rules
            .iter()
            .filter_map(|rule| {
                let public = normalize_prefix(&rule.public_url);
                let lan = normalize_prefix(&rule.lan_url);
                if public.is_empty() || lan.is_empty() {
                    return None;
                }
                match self.direction {
                    Direction::Lan => Some((public, lan)),
                    Direction::Public => Some((lan, public)),
                }
            })
            .collect()
    }

    /// 保存配置时的结构校验：允许「暂时没有规则」，但已有规则必须完整、合法且不重复。
    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();

        if !(1..=MAX_CONCURRENCY).contains(&self.concurrency) {
            issues.push(ValidationIssue::new(
                "strm_url_switch.concurrency",
                format!("并发数需在 1-{MAX_CONCURRENCY} 之间"),
            ));
        }

        let mut seen_public: Vec<(String, usize)> = Vec::new();
        let mut seen_lan: Vec<(String, usize)> = Vec::new();

        for (index, rule) in self.rules.iter().enumerate() {
            let base = format!("strm_url_switch.rules[{index}]");
            let public = normalize_prefix(&rule.public_url);
            let lan = normalize_prefix(&rule.lan_url);

            let public_ok = validate_base_url(&public, &format!("{base}.public_url"), &mut issues);
            let lan_ok = validate_base_url(&lan, &format!("{base}.lan_url"), &mut issues);

            if public_ok && lan_ok && public.eq_ignore_ascii_case(&lan) {
                issues.push(ValidationIssue::new(
                    format!("{base}.lan_url"),
                    "公网地址与局域网地址不能相同",
                ));
            }

            if public_ok {
                record_duplicate(&mut seen_public, &public, index, "公网地址", &mut issues);
            }
            if lan_ok {
                record_duplicate(&mut seen_lan, &lan, index, "局域网地址", &mut issues);
            }
        }

        issues
    }

    /// 运行前的校验：在结构校验之上要求至少有一条可用规则。
    pub fn validate_for_run(&self) -> Vec<ValidationIssue> {
        let mut issues = self.validate();
        if self.pairs().is_empty() {
            issues.push(ValidationIssue::blocking(
                "strm_url_switch.rules",
                "还没有可用的映射规则，请先填写公网地址与局域网地址",
            ));
        }
        issues
    }
}

fn validate_base_url(value: &str, field: &str, issues: &mut Vec<ValidationIssue>) -> bool {
    if value.is_empty() {
        issues.push(ValidationIssue::new(field, "地址不能为空"));
        return false;
    }
    if value.split_whitespace().count() != 1 {
        issues.push(ValidationIssue::new(field, "地址中间不能包含空白字符"));
        return false;
    }
    match reqwest::Url::parse(value) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.host_str().is_some() => {
            if url.query().is_some() || url.fragment().is_some() {
                issues.push(ValidationIssue::new(
                    field,
                    "这里只填地址前缀，不要带 ? 查询串或 # 片段",
                ));
                return false;
            }
            true
        }
        _ => {
            issues.push(ValidationIssue::new(
                field,
                "需为 http(s) 完整地址，例如 https://pan.example.com",
            ));
            false
        }
    }
}

fn record_duplicate(
    seen: &mut Vec<(String, usize)>,
    value: &str,
    index: usize,
    label: &str,
    issues: &mut Vec<ValidationIssue>,
) {
    if let Some((_, first)) = seen
        .iter()
        .find(|(item, _)| item.eq_ignore_ascii_case(value))
    {
        issues.push(ValidationIssue::new(
            format!("strm_url_switch.rules[{index}]"),
            format!("{label}与第 {} 条规则重复，无法确定替换顺序", first + 1),
        ));
        return;
    }
    seen.push((value.to_string(), index));
}

fn normalize_prefix(value: &str) -> String {
    value.trim().trim_end_matches('/').to_string()
}

/// 一个待处理的任务输出目录；任务 ID 只用于报告，实际写盘范围完全由目录决定。
#[derive(Debug, Clone)]
pub struct RunTarget {
    pub task_id: String,
    pub target_dir: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RunReport {
    pub dry_run: bool,
    pub direction: String,
    pub started_at: String,
    pub finished_at: String,
    pub duration_ms: u64,
    pub task_count: usize,
    pub dir_count: u64,
    pub file_count: u64,
    pub rewritten_count: u64,
    pub already_count: u64,
    pub unmatched_count: u64,
    pub failed_count: u64,
    pub symlink_skipped_count: u64,
    pub tasks: Vec<TaskReport>,
    /// 完整改写记录，供面板日志弹窗分页浏览；最多 CHANGE_LOG_LIMIT 条。
    pub changes: Vec<ChangeSample>,
    pub changes_truncated: bool,
    /// 结果页内嵌展示的前 20 条预览；弹窗使用 changes。
    pub samples: Vec<ChangeSample>,
    pub samples_truncated: bool,
    pub failures: Vec<FileFailure>,
    pub failures_truncated: bool,
    pub errors: Vec<String>,
}

impl RunReport {
    pub fn failed(message: impl Into<String>) -> Self {
        let now = now_rfc3339();
        Self {
            started_at: now.clone(),
            finished_at: now,
            errors: vec![message.into()],
            ..Self::default()
        }
    }

    fn push_error(&mut self, message: String) {
        if self.errors.len() < ERROR_LIMIT {
            self.errors.push(message);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TaskReport {
    pub task_id: String,
    pub target_dir: String,
    pub file_count: u64,
    pub rewritten_count: u64,
    pub already_count: u64,
    pub unmatched_count: u64,
    pub failed_count: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangeSample {
    pub task_id: String,
    pub path: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileFailure {
    pub path: String,
    pub message: String,
}

struct FileJob {
    task_index: usize,
    path: PathBuf,
}

enum OutcomeKind {
    Rewritten,
    Already,
    Unmatched,
    Failed,
}

struct FileOutcome {
    task_index: usize,
    kind: OutcomeKind,
    path: PathBuf,
    change: Option<(String, String)>,
    message: Option<String>,
}

enum Rewrite {
    Changed { from: String, to: String },
    Already,
    Unmatched,
}

/// 执行（或试运行）一次地址替换。`dry_run` 只统计与返回样例，不写盘。
pub fn execute(config: &StrmUrlSwitchConfig, targets: &[RunTarget], dry_run: bool) -> RunReport {
    let started = Instant::now();
    let started_at = now_rfc3339();
    let pairs = config.pairs();

    let mut report = RunReport {
        dry_run,
        direction: config.direction.as_str().to_string(),
        started_at,
        task_count: targets.len(),
        ..RunReport::default()
    };

    if pairs.is_empty() {
        report.push_error("没有可用的映射规则，本次未处理任何文件".to_string());
        return finish(report, started);
    }

    let mut jobs: Vec<FileJob> = Vec::new();

    for (task_index, target) in targets.iter().enumerate() {
        let mut task = TaskReport {
            task_id: target.task_id.clone(),
            target_dir: target.target_dir.display().to_string(),
            ..TaskReport::default()
        };

        match fs::metadata(&target.target_dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                task.error = Some("输出路径不是目录".to_string());
                report.tasks.push(task);
                continue;
            }
            Err(err) => {
                task.error = Some(format!("目录不可访问：{err}"));
                report.tasks.push(task);
                continue;
            }
        }

        let mut stack = vec![target.target_dir.clone()];
        while let Some(dir) = stack.pop() {
            report.dir_count += 1;
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(err) => {
                    report.push_error(format!("读取目录失败 {}：{err}", dir.display()));
                    continue;
                }
            };

            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(err) => {
                        report.push_error(format!("读取目录项失败 {}：{err}", dir.display()));
                        continue;
                    }
                };

                let file_type = match entry.file_type() {
                    Ok(file_type) => file_type,
                    Err(err) => {
                        report.push_error(format!(
                            "读取文件类型失败 {}：{err}",
                            entry.path().display()
                        ));
                        continue;
                    }
                };

                // 不跟随符号链接：否则一个指向输出目录之外的链接就能让插件写到别处。
                if file_type.is_symlink() {
                    report.symlink_skipped_count += 1;
                    continue;
                }
                if file_type.is_dir() {
                    stack.push(entry.path());
                    continue;
                }
                if !file_type.is_file() {
                    continue;
                }

                let path = entry.path();
                let is_strm = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("strm"));
                if !is_strm {
                    continue;
                }

                task.file_count += 1;
                jobs.push(FileJob { task_index, path });
            }
        }

        report.tasks.push(task);
    }

    report.file_count = jobs.len() as u64;

    for outcome in process(&jobs, &pairs, dry_run, config.concurrency) {
        match outcome.kind {
            OutcomeKind::Rewritten => {
                report.rewritten_count += 1;
                if let Some(task) = report.tasks.get_mut(outcome.task_index) {
                    task.rewritten_count += 1;
                }
                if let Some((from, to)) = outcome.change {
                    let task_id = report
                        .tasks
                        .get(outcome.task_index)
                        .map(|task| task.task_id.clone())
                        .unwrap_or_default();
                    if report.changes.len() < CHANGE_LOG_LIMIT {
                        report.changes.push(ChangeSample {
                            task_id,
                            path: outcome.path.display().to_string(),
                            from,
                            to,
                        });
                    } else {
                        report.changes_truncated = true;
                    }
                }
            }
            OutcomeKind::Already => {
                report.already_count += 1;
                if let Some(task) = report.tasks.get_mut(outcome.task_index) {
                    task.already_count += 1;
                }
            }
            OutcomeKind::Unmatched => {
                report.unmatched_count += 1;
                if let Some(task) = report.tasks.get_mut(outcome.task_index) {
                    task.unmatched_count += 1;
                }
            }
            OutcomeKind::Failed => {
                report.failed_count += 1;
                if let Some(task) = report.tasks.get_mut(outcome.task_index) {
                    task.failed_count += 1;
                }
                if report.failures.len() < FAILURE_LIMIT {
                    report.failures.push(FileFailure {
                        path: outcome.path.display().to_string(),
                        message: outcome.message.unwrap_or_else(|| "未知错误".to_string()),
                    });
                } else {
                    report.failures_truncated = true;
                }
            }
        }
    }

    finish(report, started)
}

fn finish(mut report: RunReport, started: Instant) -> RunReport {
    report.samples = report.changes.iter().take(SAMPLE_LIMIT).cloned().collect();
    report.samples_truncated = report.changes_truncated || report.changes.len() > SAMPLE_LIMIT;
    report.finished_at = now_rfc3339();
    report.duration_ms = started.elapsed().as_millis() as u64;
    report
}

fn process(
    jobs: &[FileJob],
    pairs: &[(String, String)],
    dry_run: bool,
    concurrency: usize,
) -> Vec<FileOutcome> {
    let workers = concurrency.clamp(1, MAX_CONCURRENCY).min(jobs.len().max(1));
    if jobs.len() <= 1 || workers <= 1 {
        return jobs
            .iter()
            .map(|job| rewrite_job(job, pairs, dry_run))
            .collect();
    }

    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<FileOutcome>> = Mutex::new(Vec::with_capacity(jobs.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    let outcome = rewrite_job(job, pairs, dry_run);
                    results
                        .lock()
                        .unwrap_or_else(|err| err.into_inner())
                        .push(outcome);
                }
            });
        }
    });

    match results.into_inner() {
        Ok(outcomes) => outcomes,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn rewrite_job(job: &FileJob, pairs: &[(String, String)], dry_run: bool) -> FileOutcome {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rewrite_file(&job.path, pairs, dry_run)
    }));
    match outcome {
        Ok(Ok(result)) => rewrite_outcome(job, Ok(result)),
        Ok(Err(err)) => FileOutcome {
            task_index: job.task_index,
            kind: OutcomeKind::Failed,
            path: job.path.clone(),
            change: None,
            message: Some(err.to_string()),
        },
        Err(_) => FileOutcome {
            task_index: job.task_index,
            kind: OutcomeKind::Failed,
            path: job.path.clone(),
            change: None,
            message: Some("处理文件时发生内部异常，已跳过该文件".to_string()),
        },
    }
}

fn rewrite_outcome(job: &FileJob, result: io::Result<Rewrite>) -> FileOutcome {
    match result {
        Ok(Rewrite::Changed { from, to }) => FileOutcome {
            task_index: job.task_index,
            kind: OutcomeKind::Rewritten,
            path: job.path.clone(),
            change: Some((from, to)),
            message: None,
        },
        Ok(Rewrite::Already) => FileOutcome {
            task_index: job.task_index,
            kind: OutcomeKind::Already,
            path: job.path.clone(),
            change: None,
            message: None,
        },
        Ok(Rewrite::Unmatched) => FileOutcome {
            task_index: job.task_index,
            kind: OutcomeKind::Unmatched,
            path: job.path.clone(),
            change: None,
            message: None,
        },
        Err(err) => FileOutcome {
            task_index: job.task_index,
            kind: OutcomeKind::Failed,
            path: job.path.clone(),
            change: None,
            message: Some(err.to_string()),
        },
    }
}

fn rewrite_file(path: &Path, pairs: &[(String, String)], dry_run: bool) -> io::Result<Rewrite> {
    let bytes = fs::read(path)?;
    let text = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "文件不是 UTF-8 文本"))?;
    let trimmed = text.trim();

    if trimmed.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "文件内容为空，无法识别播放地址",
        ));
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "文件内容不是单行地址，已跳过以免破坏文件",
        ));
    }

    // 先判断是否已经是目标地址：重复运行必须幂等，不能再被其它规则改写。
    if pairs
        .iter()
        .any(|(_, target)| strip_prefix_url(trimmed, target).is_some())
    {
        return Ok(Rewrite::Already);
    }

    for (source, target) in pairs {
        let Some(rest) = strip_prefix_url(trimmed, source) else {
            continue;
        };
        let to = format!("{target}{rest}");
        if to == trimmed {
            return Ok(Rewrite::Already);
        }
        if !dry_run {
            let suffix = if text.ends_with("\r\n") {
                "\r\n"
            } else if text.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            write_atomic(path, format!("{to}{suffix}").as_bytes())?;
        }
        return Ok(Rewrite::Changed {
            from: trimmed.to_string(),
            to,
        });
    }

    Ok(Rewrite::Unmatched)
}

/// 前缀匹配必须以主机边界结束：`https://a.example.com` 不能命中
/// `https://a.example.com.evil.com`。
fn strip_prefix_url<'a>(url: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() || url.len() < prefix.len() {
        return None;
    }
    // URL 可能包含中文路径；字节长度落在多字节字符内部只表示不匹配，不能切字符串。
    let head = url.get(..prefix.len())?;
    let rest = url.get(prefix.len()..)?;
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#') {
        Some(rest)
    } else {
        None
    }
}

fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = dir.join(format!(
        ".{file_name}.autofilm-plugin-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));

    let permissions = fs::metadata(path).ok().map(|meta| meta.permissions());

    let result = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        if let Some(permissions) = permissions {
            let _ = fs::set_permissions(&temp, permissions);
        }
        fs::rename(&temp, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn now_rfc3339() -> String {
    Local::now().to_rfc3339_opts(SecondsFormat::Secs, true)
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
            "autofilm-strm-switch-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn config(direction: Direction) -> StrmUrlSwitchConfig {
        StrmUrlSwitchConfig {
            direction,
            rules: vec![UrlRule {
                public_url: "https://pan.example.com".to_string(),
                lan_url: "http://192.168.1.10:5244".to_string(),
            }],
            concurrency: 2,
        }
    }

    fn target(dir: PathBuf) -> RunTarget {
        RunTarget {
            task_id: "测试任务".to_string(),
            target_dir: dir,
        }
    }

    #[test]
    fn prefix_match_stops_at_host_boundary() {
        assert_eq!(
            strip_prefix_url("https://pan.example.com/d/a.mkv", "https://pan.example.com"),
            Some("/d/a.mkv")
        );
        assert_eq!(
            strip_prefix_url("HTTPS://PAN.EXAMPLE.COM/d/a.mkv", "https://pan.example.com"),
            Some("/d/a.mkv")
        );
        assert_eq!(
            strip_prefix_url(
                "https://pan.example.com.evil.com/d/a.mkv",
                "https://pan.example.com"
            ),
            None
        );
        assert_eq!(
            strip_prefix_url("https://pan.example.com:8443/d", "https://pan.example.com"),
            None
        );
        assert_eq!(strip_prefix_url("https://pan.example.com", ""), None);
    }

    #[test]
    fn non_ascii_prefix_length_never_slices_inside_utf8() {
        // 原实现按字节长度 split_at 会在多字节字符中间 panic；现在必须只判为不匹配。
        assert_eq!(strip_prefix_url("http://a/中文", "http://a/中x"), None);
        assert_eq!(
            strip_prefix_url("http://a/中/路径", "http://a/中"),
            Some("/路径")
        );
    }

    #[test]
    fn invalid_utf8_file_fails_without_aborting_other_files() {
        let dir = temp_dir("utf8");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("bad.strm"), [0xff, 0xfe, 0xfd]).unwrap();
        fs::write(dir.join("good.strm"), "https://pan.example.com/d/good.mkv").unwrap();
        let report = execute(&config(Direction::Lan), &[target(dir.clone())], false);
        assert_eq!(report.failed_count, 1);
        assert_eq!(report.rewritten_count, 1);
        assert_eq!(
            fs::read_to_string(dir.join("good.strm")).unwrap(),
            "http://192.168.1.10:5244/d/good.mkv"
        );
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rewrites_only_matching_strm_files_and_is_idempotent() {
        let dir = temp_dir("basic");
        fs::create_dir_all(dir.join("子目录")).unwrap();
        fs::write(
            dir.join("子目录/01.strm"),
            "https://pan.example.com/d/ani/01.mkv?sign=abc\n",
        )
        .unwrap();
        fs::write(
            dir.join("already.strm"),
            "http://192.168.1.10:5244/d/ani/02.mkv",
        )
        .unwrap();
        fs::write(
            dir.join("unmatched.strm"),
            "https://other.example.com/d/ani/03.mkv",
        )
        .unwrap();
        fs::write(dir.join("cover.nfo"), "https://pan.example.com/d/x.jpg").unwrap();

        let cfg = config(Direction::Lan);
        let report = execute(&cfg, &[target(dir.clone())], false);

        assert_eq!(report.file_count, 3);
        assert_eq!(report.rewritten_count, 1);
        assert_eq!(report.already_count, 1);
        assert_eq!(report.unmatched_count, 1);
        assert_eq!(report.failed_count, 0);
        assert_eq!(report.tasks.len(), 1);
        assert_eq!(report.tasks[0].rewritten_count, 1);
        assert_eq!(
            fs::read_to_string(dir.join("子目录/01.strm")).unwrap(),
            "http://192.168.1.10:5244/d/ani/01.mkv?sign=abc\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("unmatched.strm")).unwrap(),
            "https://other.example.com/d/ani/03.mkv"
        );
        assert_eq!(
            fs::read_to_string(dir.join("cover.nfo")).unwrap(),
            "https://pan.example.com/d/x.jpg"
        );

        let again = execute(&cfg, &[target(dir.clone())], false);
        assert_eq!(again.rewritten_count, 0, "重复运行不应再改写已切换的文件");
        assert_eq!(again.already_count, 2);

        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn dry_run_reports_without_writing() {
        let dir = temp_dir("dry-run");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.strm"), "https://pan.example.com/d/a.mkv").unwrap();

        let report = execute(&config(Direction::Lan), &[target(dir.clone())], true);
        assert!(report.dry_run);
        assert_eq!(report.rewritten_count, 1);
        assert_eq!(report.samples.len(), 1);
        assert_eq!(report.samples[0].to, "http://192.168.1.10:5244/d/a.mkv");
        assert_eq!(
            fs::read_to_string(dir.join("a.strm")).unwrap(),
            "https://pan.example.com/d/a.mkv",
            "试运行不能写盘"
        );

        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rewrite_log_keeps_all_records_for_browsing() {
        let dir = temp_dir("change-log");
        fs::create_dir_all(&dir).unwrap();
        for index in 0..25 {
            fs::write(
                dir.join(format!("{index:02}.strm")),
                format!("https://pan.example.com/d/{index:02}.mkv?sign=abc"),
            )
            .unwrap();
        }

        let report = execute(&config(Direction::Lan), &[target(dir.clone())], true);
        assert_eq!(report.rewritten_count, 25);
        assert_eq!(report.changes.len(), 25, "弹窗需要完整记录，而不只是样例");
        assert!(!report.changes_truncated);
        assert_eq!(report.samples.len(), SAMPLE_LIMIT);
        assert!(report.samples_truncated);
        assert!(
            report
                .changes
                .iter()
                .all(|change| change.task_id == "测试任务")
        );
        assert!(
            report
                .changes
                .iter()
                .all(|change| change.to.contains("?sign=abc"))
        );

        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rewrite_log_stops_at_limit_and_marks_truncation() {
        let dir = temp_dir("change-log-limit");
        fs::create_dir_all(&dir).unwrap();
        for index in 0..=CHANGE_LOG_LIMIT {
            fs::write(
                dir.join(format!("{index:04}.strm")),
                format!("https://pan.example.com/d/{index:04}.mkv"),
            )
            .unwrap();
        }

        let report = execute(&config(Direction::Lan), &[target(dir.clone())], true);
        assert_eq!(report.rewritten_count, CHANGE_LOG_LIMIT as u64 + 1);
        assert_eq!(report.changes.len(), CHANGE_LOG_LIMIT);
        assert!(report.changes_truncated);
        assert_eq!(report.samples.len(), SAMPLE_LIMIT);
        assert!(report.samples_truncated);

        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn public_direction_reverses_the_mapping() {
        let dir = temp_dir("reverse");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.strm"), "http://192.168.1.10:5244/d/a.mkv").unwrap();

        let report = execute(&config(Direction::Public), &[target(dir.clone())], false);
        assert_eq!(report.rewritten_count, 1);
        assert_eq!(
            fs::read_to_string(dir.join("a.strm")).unwrap(),
            "https://pan.example.com/d/a.mkv"
        );

        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_target_directory_is_reported_per_task() {
        let report = execute(
            &config(Direction::Lan),
            &[target(temp_dir("does-not-exist"))],
            false,
        );
        assert_eq!(report.tasks.len(), 1);
        assert!(report.tasks[0].error.is_some());
        assert_eq!(report.file_count, 0);
    }

    #[test]
    fn validation_rejects_incomplete_duplicate_and_invalid_rules() {
        let mut cfg = config(Direction::Lan);
        cfg.concurrency = 0;
        cfg.rules.push(UrlRule {
            public_url: "https://pan.example.com/".to_string(),
            lan_url: "".to_string(),
        });
        let issues = cfg.validate();
        let fields: Vec<&str> = issues.iter().map(|issue| issue.field.as_str()).collect();
        assert!(
            fields.contains(&"strm_url_switch.concurrency"),
            "{issues:?}"
        );
        assert!(
            fields.contains(&"strm_url_switch.rules[1].lan_url"),
            "{issues:?}"
        );

        let duplicate = StrmUrlSwitchConfig {
            direction: Direction::Lan,
            rules: vec![
                UrlRule {
                    public_url: "https://pan.example.com".to_string(),
                    lan_url: "http://192.168.1.10:5244".to_string(),
                },
                UrlRule {
                    public_url: "https://PAN.example.com/".to_string(),
                    lan_url: "http://192.168.1.11:5244".to_string(),
                },
            ],
            concurrency: 4,
        };
        let issues = duplicate.validate();
        assert!(
            issues
                .iter()
                .any(|issue| issue.field == "strm_url_switch.rules[1]"),
            "{issues:?}"
        );

        let bad = StrmUrlSwitchConfig {
            direction: Direction::Lan,
            rules: vec![UrlRule {
                public_url: "ftp://pan.example.com".to_string(),
                lan_url: "http://192.168.1.10:5244?x=1".to_string(),
            }],
            concurrency: 4,
        };
        assert_eq!(bad.validate().len(), 2, "{:?}", bad.validate());
    }

    #[test]
    fn empty_rules_are_saveable_but_not_runnable() {
        let cfg = StrmUrlSwitchConfig::default();
        assert!(cfg.validate().is_empty(), "允许保存空规则以便清空配置");
        assert!(
            !cfg.validate_for_run().is_empty(),
            "运行时必须至少有一条规则"
        );
    }

    #[test]
    fn idempotent_check_wins_over_source_match() {
        let dir = temp_dir("idempotent");
        fs::create_dir_all(&dir).unwrap();
        // 同时把目标地址配成另一条规则的源地址：重复运行时仍必须跳过。
        fs::write(dir.join("a.strm"), "http://192.168.1.10:5244/d/a.mkv").unwrap();
        let mut cfg = config(Direction::Lan);
        cfg.rules.push(UrlRule {
            public_url: "http://192.168.1.10:5244".to_string(),
            lan_url: "http://10.0.0.2:5244".to_string(),
        });

        let report = execute(&cfg, &[target(dir.clone())], false);
        assert_eq!(report.rewritten_count, 0);
        assert_eq!(report.already_count, 1);

        fs::remove_dir_all(dir).ok();
    }
}
