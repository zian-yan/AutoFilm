use std::{
    collections::{HashMap, VecDeque},
    fmt::Debug,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};

use chrono::Utc;
use chrono_tz::Tz;
use tracing::{
    Event, Id, Subscriber,
    field::{Field, Visit},
    span::Attributes,
};
use tracing_subscriber::{
    layer::{Context, Layer},
    registry::LookupSpan,
};

pub const MAX_LINES: usize = 1024;
const LOG_KEEP_DAYS: u64 = 7;
const KEY_FIELD: &str = "task_log_key";

static STORE: OnceLock<TaskLogStore> = OnceLock::new();

pub fn init(root: impl Into<PathBuf>, tz: Tz) -> io::Result<()> {
    let root = root.into();
    fs::create_dir_all(&root)?;
    let _ = STORE.set(TaskLogStore::new(root, tz));
    Ok(())
}

pub fn get() -> Option<&'static TaskLogStore> {
    STORE.get()
}

pub fn prune(active_keys: &[String]) {
    if let Some(store) = get() {
        store.prune(active_keys);
    }
}

pub fn task_span(key: &str) -> tracing::Span {
    tracing::info_span!("task_run", task_log_key = key)
}

pub fn task_key(module: &str, id: &str) -> String {
    format!("{module}:{id}")
}

pub struct TaskLogStore {
    root: PathBuf,
    tz: Tz,
    buffers: Mutex<HashMap<String, Buffer>>,
}

struct Buffer {
    lines: VecDeque<String>,
    disk_lines: usize,
    /// `lines[0]` 的绝对序号（从 0 开始，随前端轮询递增）。
    base_seq: u64,
    /// 下一条日志将会拿到的序号。
    next_seq: u64,
    /// 常驻写句柄：每行重新 open/close 一次是纯浪费（Windows 上尤其明显）。
    writer: Option<fs::File>,
}

impl Buffer {
    fn empty() -> Self {
        Self {
            lines: VecDeque::new(),
            disk_lines: 0,
            base_seq: 0,
            next_seq: 0,
            writer: None,
        }
    }

    fn from_lines(lines: VecDeque<String>) -> Self {
        let disk_lines = lines.len();
        let next_seq = lines.len() as u64;
        Self {
            lines,
            disk_lines,
            base_seq: 0,
            next_seq,
            writer: None,
        }
    }

    /// 追加一行并推进序号；超过水位时同步推进 `base_seq`，保证序号连续。
    fn push(&mut self, line: String) {
        if self.lines.len() >= MAX_LINES {
            self.lines.pop_front();
            self.base_seq += 1;
        }
        self.lines.push_back(line);
        self.next_seq += 1;
    }

    fn write_line(&mut self, path: &Path, line: &str) -> io::Result<()> {
        if self.writer.is_none() {
            self.writer = Some(OpenOptions::new().create(true).append(true).open(path)?);
        }
        let file = self.writer.as_mut().expect("writer just opened");
        writeln!(file, "{line}")
    }

    /// 关闭写句柄。整份重写文件前必须先调用：Windows 上仍持有写句柄时
    /// `File::create` 会因共享冲突失败。
    fn close_writer(&mut self) {
        self.writer = None;
    }

    /// 取 `since` 之后的行。`since` 落在窗口之外（太久没拉、进程重启后序号归零）
    /// 时必须重置，否则前端会误以为「没有新日志」而一直空着。
    fn slice_since(&self, since: Option<u64>) -> LogSlice {
        let reset = match since {
            Some(since) => since < self.base_seq || since > self.next_seq,
            None => true,
        };
        let lines = if reset {
            self.lines.iter().cloned().collect()
        } else {
            let skip = (since.unwrap_or(self.next_seq) - self.base_seq) as usize;
            self.lines.iter().skip(skip).cloned().collect()
        };
        LogSlice {
            lines,
            base_seq: self.base_seq,
            next_seq: self.next_seq,
            reset,
        }
    }
}

/// 一次增量读取的结果。
///
/// - `lines`：`since` 之后的新行；`reset = true` 时是当前窗口内的全部行。
/// - `base_seq` / `next_seq`：下一轮请求把 `next_seq` 作为 `since` 回传即可。
#[derive(Debug)]
pub struct LogSlice {
    pub lines: Vec<String>,
    pub base_seq: u64,
    pub next_seq: u64,
    pub reset: bool,
}

impl TaskLogStore {
    pub fn new(root: PathBuf, tz: Tz) -> Self {
        Self {
            root,
            tz,
            buffers: Mutex::new(HashMap::new()),
        }
    }

    fn timestamp(&self) -> String {
        Utc::now()
            .with_timezone(&self.tz)
            .format("%m-%d %H:%M:%S")
            .to_string()
    }

    fn path_for(root: &Path, key: &str) -> PathBuf {
        root.join(format!("{}-{:016x}.log", safe_prefix(key), fnv1a64(key)))
    }

    fn load_from_disk(root: &Path, key: &str) -> Buffer {
        let path = Self::path_for(root, key);
        let Ok(content) = fs::read_to_string(&path) else {
            return Buffer::empty();
        };
        let mut lines: VecDeque<String> = content.lines().map(str::to_string).collect();
        if lines.len() > MAX_LINES {
            while lines.len() > MAX_LINES {
                lines.pop_front();
            }
            let _ = write_lines(&path, &lines);
        }
        Buffer::from_lines(lines)
    }

    pub fn append(&self, key: &str, line: &str) {
        let clean = sanitize_line(line);
        let path = Self::path_for(&self.root, key);
        let mut buffers = self.buffers.lock().unwrap_or_else(|err| err.into_inner());
        let buffer = buffers
            .entry(key.to_string())
            .or_insert_with(|| Self::load_from_disk(&self.root, key));

        buffer.push(clean.clone());

        match buffer.write_line(&path, &clean) {
            Ok(()) => buffer.disk_lines += 1,
            Err(err) => {
                // 句柄可能已失效（文件被删/权限变化），丢弃后下次重开。
                buffer.close_writer();
                eprintln!("写入任务日志失败 ({}): {err}", path.display());
            }
        }

        if buffer.disk_lines > MAX_LINES * 2 {
            buffer.close_writer();
            match write_lines(&path, &buffer.lines) {
                Ok(()) => buffer.disk_lines = buffer.lines.len(),
                Err(err) => eprintln!("回写任务日志失败 ({}): {err}", path.display()),
            }
        }
    }

    pub fn read(&self, key: &str) -> Vec<String> {
        self.read_since(key, None).lines
    }

    /// 只返回 `since` 之后的新行（`since` 取上一轮的 `next_seq`）。
    ///
    /// 面板每 500ms 轮询一次，全量重发 1024 行会让每次轮询都搬运几十 KB 并重建整段 DOM；
    /// 增量之后每次只回真正新增的行。
    pub fn read_since(&self, key: &str, since: Option<u64>) -> LogSlice {
        if let Some(slice) = {
            let buffers = self.buffers.lock().unwrap_or_else(|err| err.into_inner());
            buffers.get(key).map(|buffer| buffer.slice_since(since))
        } {
            return slice;
        }

        if !Self::path_for(&self.root, key).is_file() {
            return LogSlice {
                lines: Vec::new(),
                base_seq: 0,
                next_seq: 0,
                reset: true,
            };
        }
        // 首次从磁盘载入时序号空间是全新的，必须让前端整体重绘一次（reset = true），
        // 否则重启前的旧 `since` 会被当成「已经看过」而漏掉内容。
        let buffer = Self::load_from_disk(&self.root, key);
        let slice = buffer.slice_since(None);
        if !buffer.lines.is_empty() {
            let mut buffers = self.buffers.lock().unwrap_or_else(|err| err.into_inner());
            buffers.entry(key.to_string()).or_insert(buffer);
        }
        slice
    }

    pub fn prune(&self, active_keys: &[String]) {
        {
            let mut buffers = self.buffers.lock().unwrap_or_else(|err| err.into_inner());
            buffers.retain(|key, _| active_keys.iter().any(|active| active == key));
        }

        let Some(cutoff) =
            SystemTime::now().checked_sub(Duration::from_secs(LOG_KEEP_DAYS * 86400))
        else {
            return;
        };
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("log") {
                continue;
            }
            let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) else {
                continue;
            };
            if modified < cutoff && fs::remove_file(&path).is_err() {
                eprintln!("清理过期任务日志失败 ({})", path.display());
            }
        }
    }
}

fn write_lines(path: &Path, lines: &VecDeque<String>) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    for line in lines {
        writeln!(file, "{line}")?;
    }
    Ok(())
}

fn sanitize_line(line: &str) -> String {
    line.replace(['\r', '\n'], " ")
}

fn safe_prefix(key: &str) -> String {
    let mut out = String::new();
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric()
            || ch == '-'
            || ch == '_'
            || (!ch.is_ascii() && !ch.is_control())
        {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.chars().count() >= 32 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "task".to_string()
    } else {
        trimmed
    }
}

fn fnv1a64(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Clone)]
struct SpanKey(String);

#[derive(Default)]
struct EventVisitor {
    key: Option<String>,
    message: String,
    fields: Vec<String>,
}

fn unquote(text: &str) -> String {
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        text[1..text.len() - 1].to_string()
    } else {
        text.to_string()
    }
}

impl Visit for EventVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let text = unquote(&format!("{value:?}"));
        match field.name() {
            KEY_FIELD => self.key = Some(text),
            "message" => self.message = text,
            name => self.fields.push(format!("{name}={text}")),
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            KEY_FIELD => self.key = Some(value.to_string()),
            "message" => self.message = value.to_string(),
            name => self.fields.push(format!("{name}={value}")),
        }
    }
}

pub struct TaskLogLayer;

impl<S> Layer<S> for TaskLogLayer
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let mut visitor = EventVisitor::default();
        attrs.record(&mut visitor);
        let Some(key) = visitor.key else { return };
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(SpanKey(key));
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let Some(store) = get() else { return };
        let Some(scope) = ctx.event_scope(event) else {
            return;
        };

        let mut key = None;
        for span in scope {
            let extensions = span.extensions();
            if let Some(found) = extensions.get::<SpanKey>() {
                key = Some(found.0.clone());
                break;
            }
        }
        let Some(key) = key else { return };

        let mut visitor = EventVisitor::default();
        event.record(&mut visitor);
        let meta = event.metadata();
        let timestamp = store.timestamp();
        let mut line = timestamp;
        line.push(' ');
        if let Some(tag) = crate::logging::level_tag(meta.level()) {
            line.push_str(tag);
            line.push(' ');
        }
        line.push_str(&visitor.message);
        if !visitor.fields.is_empty() {
            line.push(' ');
            line.push_str(&visitor.fields.join(" "));
        }
        store.append(&key, &line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("autofilm-task-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn line_text(index: usize) -> String {
        format!("line-{index:04}")
    }

    #[test]
    fn empty_task_has_no_lines() {
        let root = temp_root("empty");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        assert!(store.read("alist2strm:从未运行").is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn continuous_append_keeps_chronological_order() {
        let root = temp_root("order");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let key = "alist2strm:国产剧";
        for index in 0..12 {
            store.append(key, &line_text(index));
            let visible = store.read(key);
            assert_eq!(visible.len(), index + 1);
            assert_eq!(visible[index], line_text(index));
        }
        assert_eq!(store.read(key)[0], line_text(0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn running_task_log_grows_and_stays_readable() {
        let root = temp_root("running");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let key = "alist2strm:运行中任务";
        let mut snapshots = Vec::new();
        for index in 0..5 {
            store.append(key, &format!("运行中-{index}"));
            snapshots.push(store.read(key).len());
        }
        assert_eq!(snapshots, vec![1, 2, 3, 4, 5]);
        let lines = store.read(key);
        assert_eq!(lines[0], "运行中-0");
        assert_eq!(lines[4], "运行中-4");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn caps_at_1024_lines_and_keeps_newest() {
        let root = temp_root("cap");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let key = "library_poster:媒体库海报";
        let total = MAX_LINES + 37;
        for index in 0..total {
            store.append(key, &line_text(index));
        }

        let lines = store.read(key);
        assert_eq!(lines.len(), MAX_LINES, "始终只保留最近 1024 行");
        assert_eq!(lines[0], line_text(total - MAX_LINES), "最早的行已被删除");
        assert_eq!(lines[MAX_LINES - 1], line_text(total - 1));
        for (offset, line) in lines.iter().enumerate() {
            assert_eq!(*line, line_text(total - MAX_LINES + offset), "顺序必须连续");
        }

        let path = TaskLogStore::path_for(&root, key);
        let disk_lines = fs::read_to_string(path).unwrap().lines().count();
        assert!(
            disk_lines <= MAX_LINES * 2,
            "磁盘不应超过两倍水位，实际 {disk_lines} 行"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disk_file_is_compacted_once_over_high_watermark() {
        let root = temp_root("compact");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let key = "alist2strm:水位";
        let total = MAX_LINES * 3 + 50;
        for index in 0..total {
            store.append(key, &line_text(index));
        }

        let path = TaskLogStore::path_for(&root, key);
        let text = fs::read_to_string(&path).unwrap();
        let disk_lines = text.lines().count();
        assert!(
            disk_lines < total,
            "历史行不应全部留在磁盘上：{disk_lines} vs {total}"
        );
        assert!(disk_lines <= MAX_LINES * 2);

        let lines = store.read(key);
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], line_text(total - MAX_LINES));
        assert_eq!(lines[MAX_LINES - 1], line_text(total - 1));
        assert!(text.ends_with(&format!("{}\n", line_text(total - 1))));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lines_survive_store_reopen() {
        let root = temp_root("restart");
        let key = "ani2alist:新番追更";
        {
            let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
            for index in 0..MAX_LINES + 5 {
                store.append(key, &line_text(index));
            }
        }
        let reopened = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let lines = reopened.read(key);
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], line_text(5));
        assert_eq!(lines[MAX_LINES - 1], line_text(MAX_LINES + 4));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tasks_are_isolated() {
        let root = temp_root("isolated");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        store.append("alist2strm:任务A", "A-1");
        store.append("alist2strm:任务B", "B-1");
        store.append("alist2strm:任务A", "A-2");
        assert_eq!(store.read("alist2strm:任务A"), vec!["A-1", "A-2"]);
        assert_eq!(store.read("alist2strm:任务B"), vec!["B-1"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn special_characters_in_key_are_safe() {
        let root = temp_root("special");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let key = "alist2strm:../../国产剧/第一季:abc";
        store.append(key, "第一行\n第二行\r第三行");
        let lines = store.read(key);
        assert_eq!(lines.len(), 1, "多行消息必须压成一行");
        assert_eq!(lines[0], "第一行 第二行 第三行");
        let path = TaskLogStore::path_for(&root, key);
        assert_eq!(path.parent(), Some(root.as_path()), "文件名不能越出目录");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_never_creates_entries_for_unknown_keys() {
        let root = temp_root("read-no-insert");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        for index in 0..200 {
            assert!(
                store
                    .read(&format!("alist2strm:从未运行-{index}"))
                    .is_empty()
            );
        }
        assert!(
            store.buffers.lock().unwrap().is_empty(),
            "只读查询不得往 buffers 插入任何条目"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_caches_only_existing_logs_and_prune_drops_stale_entries() {
        let root = temp_root("prune");
        {
            let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
            store.append("alist2strm:保留", "line-1");
            store.append("alist2strm:已删除", "line-1");
        }
        let reopened = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        assert_eq!(reopened.read("alist2strm:保留").len(), 1);
        assert_eq!(reopened.read("alist2strm:已删除").len(), 1);
        assert!(reopened.read("alist2strm:从未运行").is_empty());
        assert_eq!(reopened.buffers.lock().unwrap().len(), 2);

        reopened.prune(&["alist2strm:保留".to_string()]);
        {
            let buffers = reopened.buffers.lock().unwrap();
            assert_eq!(buffers.len(), 1);
            assert!(buffers.contains_key("alist2strm:保留"));
        }
        assert_eq!(reopened.read("alist2strm:已删除"), vec!["line-1"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_since_returns_only_new_lines() {
        let root = temp_root("since");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let key = "alist2strm:增量";
        store.append(key, "line-0");
        store.append(key, "line-1");

        let first = store.read_since(key, None);
        assert!(first.reset, "首次读取必须要求整体重绘");
        assert_eq!(first.lines, vec!["line-0", "line-1"]);
        assert_eq!((first.base_seq, first.next_seq), (0, 2));

        let idle = store.read_since(key, Some(first.next_seq));
        assert!(!idle.reset);
        assert!(idle.lines.is_empty(), "没有新行时增量应为空");
        assert_eq!(idle.next_seq, 2);

        store.append(key, "line-2");
        let delta = store.read_since(key, Some(2));
        assert!(!delta.reset);
        assert_eq!(delta.lines, vec!["line-2"], "只回新增行");
        assert_eq!(delta.next_seq, 3);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_since_resets_when_window_slides_past_the_cursor() {
        let root = temp_root("since-window");
        let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let key = "alist2strm:窗口";
        for index in 0..MAX_LINES + 5 {
            store.append(key, &line_text(index));
        }

        let window = store.read_since(key, Some(MAX_LINES as u64 + 5));
        assert!(!window.reset, "游标正好在末尾时应为增量空回");
        assert!(window.lines.is_empty());
        assert_eq!(window.base_seq, 5, "窗口已滑过 5 行");
        assert_eq!(window.next_seq, MAX_LINES as u64 + 5);

        // 游标已被淘汰出窗口：必须 reset，否则前端会永远看不到新行。
        let stale = store.read_since(key, Some(2));
        assert!(stale.reset);
        assert_eq!(stale.lines.len(), MAX_LINES);

        // 未来序号（例如进程重启后序号归零）同样只能 reset。
        let future = store.read_since(key, Some(10_000));
        assert!(future.reset);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_since_resets_when_sequence_restarts_after_reopen() {
        let root = temp_root("since-restart");
        {
            let store = TaskLogStore::new(root.clone(), chrono_tz::UTC);
            for index in 0..3 {
                store.append("alist2strm:重启", &line_text(index));
            }
        }

        // 新实例从磁盘载入后序号从 0 重新开始，旧游标必须被识别为失效。
        let reopened = TaskLogStore::new(root.clone(), chrono_tz::UTC);
        let slice = reopened.read_since("alist2strm:重启", Some(99));
        assert!(slice.reset);
        assert_eq!(slice.lines.len(), 3);
        assert_eq!((slice.base_seq, slice.next_seq), (0, 3));

        fs::remove_dir_all(root).unwrap();
    }
}
