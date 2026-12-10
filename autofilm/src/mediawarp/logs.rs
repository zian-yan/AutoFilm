//! MediaWarp 落盘日志的读取（面板「运行日志」弹窗的数据源）。
//!
//! MediaWarp 自己按天分目录写 `<工作目录>/logs/mediawarp/<YYYY-MM-DD>/`，里面
//! 只放 `service.log`（启动、配置、错误）与 `access.log`（请求级访问日志）两个
//! 文件。面板不另存一份副本，直接读这些文件，因此弹窗里看到的内容与
//! `tail -f` 完全一致，也不存在「面板日志」与「真实日志」对不上的问题。
//!
//! 读取只做三件事：定位最近一天的分目录、从文件尾部读一段、按行切分。访问日志
//! 在图片/字幕请求密集时增长很快，所以既能按字节上限截断，也能按行数截断。

use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use chrono::NaiveDate;
use serde::Serialize;

/// 单次最多返回的行数：足够覆盖一次排障窗口，又不至于让每轮轮询都搬运整份文件。
pub const MAX_LINES: usize = 2000;

/// 单次最多读取的字节数。几百 MB 的访问日志不能整份读进内存，只从尾部读这么多。
const MAX_BYTES: u64 = 4 * 1024 * 1024;

/// 以天为单位写出、且能明确解析成日期的最小宽度：`2026-01-02`。
const DAY_LAYOUT: &str = "%Y-%m-%d";

/// 面板可切换的日志来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// `service.log`：启动、配置、错误等运行日志。
    Service,
    /// `access.log`：请求级访问日志，量很大。
    Access,
}

impl Source {
    /// 解析请求体里的 `source` 字段；缺省为服务日志。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "service" => Some(Self::Service),
            "access" => Some(Self::Access),
            _ => None,
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Service => "service.log",
            Self::Access => "access.log",
        }
    }
}

/// 一次读取的结果快照。
#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub source: Source,
    /// 实际读到的文件绝对路径；当天还没有日志（或文件被删）时为 `None`。
    pub path: Option<String>,
    /// 日志所在的分目录名（`YYYY-MM-DD`），用于在弹窗上标注是哪一天的日志。
    pub day: Option<String>,
    pub lines: Vec<String>,
    /// 是否因为上限丢掉了更早的内容。
    pub truncated: bool,
    /// 本次读到的文件末尾字节偏移，下一轮请求原样回传即可只取新增内容。
    pub offset: u64,
    /// 相对客户端游标是否发生了重置（首次读取、跨天、文件变小、积压超过上限）。
    pub reset: bool,
}

impl Snapshot {
    fn empty(source: Source, day: Option<String>) -> Self {
        Self {
            source,
            path: None,
            day,
            lines: Vec::new(),
            truncated: false,
            offset: 0,
            reset: true,
        }
    }
}

/// 读取 `dir` 下最近一天里指定来源的日志。
///
/// 找不到日期分目录、或分目录里没有该文件时返回空行集而不是错误：这两种情况在
/// 首次启动、切换 `log.*.file` 开关后都属于正常状态，应由面板显示空态提示。
pub fn read(dir: &Path, source: Source) -> Snapshot {
    read_since(dir, source, None)
}

/// 增量读取：`since = (day, offset)` 时只读该偏移之后的新增字节。
///
/// 访问日志在图片/字幕请求密集时增长很快，如果每秒都从尾部重读 4MB，
/// 面板开着日志弹窗就会持续占用磁盘与 CPU。这里只在「同一天 + 偏移未越过文件尾 +
/// 积压不超过单次读取上限」时走增量，其余情况（跨天、文件被轮转/截断、长时间没拉）
/// 一律退回整段读取并置 `reset`，保证前端不会漏内容。
pub fn read_since(dir: &Path, source: Source, since: Option<(String, u64)>) -> Snapshot {
    let Some((day_dir, day)) = latest_day_dir(dir) else {
        return Snapshot::empty(source, None);
    };

    let path = day_dir.join(source.file_name());
    let Ok(len) = fs::metadata(&path).map(|meta| meta.len()) else {
        return Snapshot::empty(source, Some(day));
    };

    if let Some((since_day, since_offset)) = since
        && since_day == day
        && since_offset <= len
        && len - since_offset <= MAX_BYTES
        && let Ok((lines, offset)) = read_from(&path, since_offset)
    {
        return Snapshot {
            source,
            path: Some(path.display().to_string()),
            day: Some(day),
            lines,
            truncated: false,
            offset,
            reset: false,
        };
    }

    let (lines, truncated, offset) =
        tail_lines(&path, MAX_LINES, MAX_BYTES).unwrap_or((Vec::new(), false, len));
    Snapshot {
        source,
        path: Some(path.display().to_string()),
        day: Some(day),
        lines,
        truncated,
        // 偏移停在最后一个完整行之后：下一轮从这里继续增量。
        offset,
        reset: true,
    }
}

/// 从 `offset` 起读到文件尾，只保留以换行结尾的完整行。
///
/// 直接按字节切分而不是 lines() 后回推长度：日志里混进非法 UTF-8 时
/// `from_utf8_lossy` 会改变长度，用原始字节定位才准确。
fn read_from(path: &Path, offset: u64) -> io::Result<(Vec<String>, u64)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if offset > len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "offset 超过文件长度",
        ));
    }
    file.seek(SeekFrom::Start(offset))?;

    let mut bytes = Vec::new();
    file.take(len - offset).read_to_end(&mut bytes)?;

    let complete = if bytes.is_empty() {
        0
    } else if bytes.ends_with(b"\n") {
        bytes.len()
    } else {
        // 末尾是写了一半的行：这一轮不返回，偏移也停在该行开头，下一轮再读。
        bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |pos| pos + 1)
    };

    let text = String::from_utf8_lossy(&bytes[..complete]);
    Ok((
        text.lines().map(str::to_string).collect(),
        offset + complete as u64,
    ))
}

/// 找出 `dir` 下日期最新的分目录，返回目录路径与其名字。
///
/// 按解析出的日期比较而不是按名字排序：旧版本 MediaWarp 用 `2006-1-2` 写目录名，
/// 字符串序会把 `2026-1-9` 排到 `2026-1-10` 之后，日期比较才正确。
fn latest_day_dir(dir: &Path) -> Option<(PathBuf, String)> {
    let entries = fs::read_dir(dir).ok()?;
    let mut best: Option<(NaiveDate, PathBuf, String)> = None;

    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(date) = NaiveDate::parse_from_str(&name, DAY_LAYOUT).ok() else {
            continue;
        };
        if best.as_ref().is_none_or(|(current, _, _)| date > *current) {
            best = Some((date, entry.path(), name));
        }
    }

    best.map(|(_, path, name)| (path, name))
}

/// 从文件尾部读出最近的若干行，返回 `(行, 是否截断, 安全偏移)`。
///
/// 先按字节上限定位起点，再按行数裁剪；因为起点很可能落在半行中间（甚至在多字节
/// 字符中间），所以第一行整行丢弃——那半行本来就不完整，显示出来只会误导。
///
/// 第三个返回值是「最后一个完整行之后」的字节位置：末尾若还留着没写完的半行，
/// 偏移会停在该行开头，下一轮增量读取才不会漏掉它。
fn tail_lines(
    path: &Path,
    max_lines: usize,
    max_bytes: u64,
) -> io::Result<(Vec<String>, bool, u64)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let skip_bytes = len > max_bytes;
    let start = if skip_bytes { len - max_bytes } else { 0 };
    if skip_bytes {
        file.seek(SeekFrom::Start(start))?;
    }

    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes)?;
    // 末尾没有换行说明最后一行还没写完：与增量读取保持一致，先不展示，
    // 等下一次读取（补上换行后）再带出来，避免同一行在整段/增量之间重复出现。
    let complete = if bytes.is_empty() {
        0
    } else if bytes.ends_with(b"\n") {
        bytes.len()
    } else {
        bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |pos| pos + 1)
    };

    // 非法字节用替换字符兜底：日志里混进半截多字节字符时不能让整个弹窗报错。
    let text = String::from_utf8_lossy(&bytes[..complete]);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if skip_bytes && !lines.is_empty() {
        lines.remove(0);
    }

    let dropped = lines.len().saturating_sub(max_lines);
    if dropped > 0 {
        lines.drain(..dropped);
    }

    Ok((lines, skip_bytes || dropped > 0, start + complete as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "autofilm-mw-logs-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_day(root: &Path, day: &str, file: &str, body: &str) -> PathBuf {
        let dir = root.join(day);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(file);
        fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn reads_service_log_from_the_latest_day() {
        let root = temp_dir("latest");
        write_day(&root, "2026-11-18", "service.log", "old\n");
        write_day(&root, "2026-11-19", "service.log", "line-1\nline-2\n");

        let snapshot = read(&root, Source::Service);
        assert_eq!(snapshot.day.as_deref(), Some("2026-11-19"));
        assert_eq!(snapshot.lines, vec!["line-1", "line-2"]);
        assert!(!snapshot.truncated);
        assert!(snapshot.path.unwrap().ends_with("service.log"));

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn picks_the_newest_day_even_with_unpadded_folder_names() {
        let root = temp_dir("unpadded");
        // 旧版本 MediaWarp 的目录名不带前导零，字符串排序会把它误判成最新的。
        write_day(&root, "2026-1-9", "service.log", "jan-9\n");
        write_day(&root, "2026-1-10", "service.log", "jan-10\n");

        let snapshot = read(&root, Source::Service);
        assert_eq!(snapshot.day.as_deref(), Some("2026-1-10"));
        assert_eq!(snapshot.lines, vec!["jan-10"]);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_directory_or_file_is_an_empty_snapshot() {
        let root = temp_dir("empty");
        assert!(read(&root, Source::Service).lines.is_empty());

        write_day(&root, "2026-11-19", "service.log", "only-service\n");
        let access = read(&root, Source::Access);
        assert!(access.lines.is_empty());
        assert!(access.path.is_none(), "文件不存在时不应给出路径");
        assert_eq!(access.day.as_deref(), Some("2026-11-19"));

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn keeps_only_the_newest_lines_when_over_the_line_limit() {
        let root = temp_dir("lines");
        let body: String = (0..MAX_LINES + 10).map(|i| format!("line-{i}\n")).collect();
        write_day(&root, "2026-11-19", "access.log", &body);

        let snapshot = read(&root, Source::Access);
        assert_eq!(snapshot.lines.len(), MAX_LINES);
        assert!(snapshot.truncated);
        assert_eq!(snapshot.lines[0], "line-10");
        assert_eq!(
            snapshot.lines[MAX_LINES - 1],
            format!("line-{}", MAX_LINES + 9)
        );

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn drops_the_partial_first_line_when_truncating_by_bytes() {
        let path =
            std::env::temp_dir().join(format!("autofilm-mw-logs-tail-{}.log", std::process::id()));
        // 每行 11 字节（含换行）：`line-0000\n`。
        let body: String = (0..20).map(|i| format!("line-{i:04}\n")).collect();
        fs::write(&path, body).unwrap();

        let (lines, truncated, offset) = tail_lines(&path, 100, 45).unwrap();

        assert!(truncated);
        // 45 字节从半行处开始，那半行必须被丢掉，其余各行保持完整。
        assert!(lines.iter().all(|line| line.starts_with("line-")));
        assert_eq!(lines.last().unwrap(), "line-0019");
        assert!(lines.len() <= 4);
        assert_eq!(
            offset,
            fs::metadata(&path).unwrap().len(),
            "完整文件应读到末尾"
        );

        fs::remove_file(&path).ok();
    }

    #[test]
    fn source_parsing_defaults_to_service() {
        assert_eq!(Source::parse(""), Some(Source::Service));
        assert_eq!(Source::parse(" Service "), Some(Source::Service));
        assert_eq!(Source::parse("ACCESS"), Some(Source::Access));
        assert_eq!(Source::parse("stdout"), None);
    }

    #[test]
    fn incremental_read_only_returns_appended_lines() {
        let root = temp_dir("incremental");
        let path = write_day(&root, "2026-11-19", "access.log", "line-1\nline-2\n");

        let first = read_since(&root, Source::Access, None);
        assert!(first.reset, "首次读取必须整段返回");
        assert_eq!(first.lines, vec!["line-1", "line-2"]);
        assert_eq!(first.offset, 14, "offset 应停在文件末尾");
        let day = first.day.clone().expect("day");

        // 没有新内容：增量应为空且不重置。
        let idle = read_since(&root, Source::Access, Some((day.clone(), first.offset)));
        assert!(!idle.reset);
        assert!(idle.lines.is_empty());
        assert_eq!(idle.offset, first.offset);

        // 追加两行后只回这两行。
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("line-3\nline-4\n");
        fs::write(&path, text).unwrap();
        let delta = read_since(&root, Source::Access, Some((day, first.offset)));
        assert!(!delta.reset);
        assert_eq!(delta.lines, vec!["line-3", "line-4"]);
        assert_eq!(delta.offset, 28);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn incremental_read_holds_back_unfinished_last_line() {
        let root = temp_dir("incremental-partial");
        let path = write_day(&root, "2026-11-19", "service.log", "done\nhalf");

        let first = read_since(&root, Source::Service, None);
        assert_eq!(first.lines, vec!["done"], "未写完的行不应展示");
        assert_eq!(first.offset, 5, "offset 不能越过未完成的行");

        // 补上剩余内容与换行后，增量应恰好带回这一整行。
        fs::write(&path, "done\nhalf-line\n").unwrap();
        let delta = read_since(
            &root,
            Source::Service,
            Some((first.day.clone().unwrap(), first.offset)),
        );
        assert!(!delta.reset);
        assert_eq!(delta.lines, vec!["half-line"]);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn incremental_read_resets_on_day_change_and_file_shrink() {
        let root = temp_dir("incremental-reset");
        write_day(&root, "2026-11-19", "access.log", "old\n");
        let first = read_since(&root, Source::Access, None);

        // 跨天：即使 offset 合法也必须整段重读。
        write_day(&root, "2026-11-20", "access.log", "new-1\nnew-2\n");
        let next_day = read_since(
            &root,
            Source::Access,
            Some(("2026-11-19".to_string(), first.offset)),
        );
        assert!(next_day.reset);
        assert_eq!(next_day.day.as_deref(), Some("2026-11-20"));
        assert_eq!(next_day.lines, vec!["new-1", "new-2"]);

        // 文件被轮转/截断：offset 超过当前长度时同样重置。
        let shrunk = read_since(&root, Source::Access, Some(("2026-11-20".to_string(), 999)));
        assert!(shrunk.reset);
        assert_eq!(shrunk.lines, vec!["new-1", "new-2"]);

        fs::remove_dir_all(&root).ok();
    }
}
