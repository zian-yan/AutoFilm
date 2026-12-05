mod daily_file_appender;
mod format;

use chrono::Utc;
use chrono_tz::Tz;
use daily_file_appender::DailyFileAppender;
use format::ReadableFormat;
use tracing::{Level, info, level_filters::LevelFilter, warn};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{
    Layer, fmt::time::FormatTime, layer::SubscriberExt, util::SubscriberInitExt,
};

use crate::task_log::TaskLogLayer;

const TIME_FORMAT: &str = "%m-%d %H:%M:%S";

pub const SUBDIR: &str = "autofilm";

#[derive(Debug, Clone)]
struct ChronoTzTimer {
    timezone: chrono_tz::Tz,
}

impl ChronoTzTimer {
    fn new(timezone: chrono_tz::Tz) -> Self {
        Self { timezone }
    }
}

impl FormatTime for ChronoTzTimer {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        let utc_now = Utc::now();

        let local_now = utc_now.with_timezone(&self.timezone);

        write!(w, "{}", local_now.format(TIME_FORMAT))
    }
}

pub(crate) fn level_tag(level: &Level) -> Option<&'static str> {
    match *level {
        Level::ERROR => Some("[ERROR]"),
        Level::WARN => Some("[WARN]"),
        Level::INFO => None,
        Level::DEBUG => Some("[DEBUG]"),
        Level::TRACE => Some("[TRACE]"),
    }
}

#[derive(Clone, Copy)]
struct QuietFilter(LevelFilter);

impl<S: tracing::Subscriber> tracing_subscriber::layer::Filter<S> for QuietFilter {
    fn enabled(
        &self,
        meta: &tracing::Metadata<'_>,
        _cx: &tracing_subscriber::layer::Context<'_, S>,
    ) -> bool {
        LevelFilter::from_level(*meta.level()) <= self.0
            && !meta.target().starts_with("tokio_cron_scheduler")
    }
}

pub struct LoggingGuard {
    _file_guard: WorkerGuard,
}

pub fn init(
    level: Level,
    log_path: &str,
    tz: Tz,
    colorful_log: bool,
) -> Result<Option<LoggingGuard>, Box<dyn std::error::Error + Send + Sync>> {
    let level_filter = LevelFilter::from_level(level);
    let tz_timer = ChronoTzTimer::new(tz);
    let filter = QuietFilter(level_filter);

    let subscriber = tracing_subscriber::registry();

    let console_layer = tracing_subscriber::fmt::layer()
        .event_format(ReadableFormat::new(tz_timer.clone(), colorful_log))
        .with_ansi(colorful_log)
        .with_filter(filter.clone());

    let subscriber = subscriber
        .with(console_layer)
        .with(TaskLogLayer.with_filter(filter.clone()));

    if log_path.is_empty() {
        subscriber.init();
        warn!("日志文件输出已禁用");
        return Ok(None);
    }

    let log_path = std::path::absolute(log_path)?.join(SUBDIR);
    std::fs::create_dir_all(&log_path)?;

    let file_appender = DailyFileAppender::new(log_path.clone(), tz)?;
    let (file_writer, file_guard) = tracing_appender::non_blocking(file_appender);

    let file_layer = tracing_subscriber::fmt::layer()
        .event_format(ReadableFormat::new(tz_timer, false))
        .with_ansi(false)
        .with_writer(file_writer)
        .with_filter(filter.clone());

    subscriber.with(file_layer).init();

    info!(log_path = %log_path.display(), "日志文件输出已启用");

    Ok(Some(LoggingGuard {
        _file_guard: file_guard,
    }))
}
