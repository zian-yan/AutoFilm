
use std::fmt;

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::{
    fmt::{FmtContext, FormatEvent, FormatFields, format::Writer, time::FormatTime},
    registry::LookupSpan,
};

use super::ChronoTzTimer;

const WARN_COLOR: &str = "\x1b[33m";
const ERROR_COLOR: &str = "\x1b[31m";
const RESET: &str = "\x1b[0m";

pub(super) struct ReadableFormat {
    timer: ChronoTzTimer,
    ansi: bool,
}

impl ReadableFormat {
    pub(super) fn new(timer: ChronoTzTimer, ansi: bool) -> Self {
        Self { timer, ansi }
    }
}

impl<S, N> FormatEvent<S, N> for ReadableFormat
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let level = *event.metadata().level();
        self.timer.format_time(&mut writer)?;
        writer.write_char(' ')?;

        if let Some(tag) = super::level_tag(&level) {
            if self.ansi {
                let color = match level {
                    Level::ERROR => ERROR_COLOR,
                    Level::WARN => WARN_COLOR,
                    _ => "",
                };
                write!(writer, "{color}{tag}{RESET} ")?;
            } else {
                write!(writer, "{tag} ")?;
            }
        }

        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}
