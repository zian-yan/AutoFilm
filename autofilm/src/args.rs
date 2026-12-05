use std::path::PathBuf;

use chrono_tz::Tz;
use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = env!("CARGO_PKG_NAME"),
    disable_version_flag = true
)]
pub struct CliArgs {
    #[arg(long, default_value_t = false)]
    pub debug: bool,

    #[arg(
        long = "config",
        value_name = "PATH",
        default_value = "config/config.yaml"
    )]
    pub config_path: PathBuf,

    #[arg(
        long = "web-config",
        value_name = "PATH",
        default_value = "config/web.yaml"
    )]
    pub web_config_path: PathBuf,

    #[arg(long = "log", value_name = "PATH", default_value = "logs")]
    pub log_path: String,

    #[arg(long, value_name = "TZ")]
    pub timezone: Option<Tz>,

    #[arg(long, default_value_t = true)]
    pub colorful_log: bool,

    #[arg(short = 'v', long = "version", default_value_t = false)]
    pub show_version: bool,
}

impl CliArgs {
    pub fn log_level(&self) -> tracing::Level {
        if self.debug {
            tracing::Level::DEBUG
        } else {
            tracing::Level::INFO
        }
    }

    pub fn app_timezone(&self) -> Tz {
        self.timezone
            .or_else(timezone_from_env)
            .or_else(|| iana_time_zone::get_timezone().ok()?.parse().ok())
            .unwrap_or(chrono_tz::UTC)
    }
}

fn timezone_from_env() -> Option<Tz> {
    let raw = std::env::var("TZ").ok()?;
    parse_tz_name(&raw)
}

fn parse_tz_name(raw: &str) -> Option<Tz> {
    let name = raw.trim().trim_start_matches(':').trim();
    if name.is_empty() {
        return None;
    }
    name.parse().ok()
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::CliArgs;

    #[test]
    fn parses_debug_flag_and_config_path() {
        let args = CliArgs::parse_from(["autofilm", "--debug", "--config", "config/demo.yaml"]);
        assert!(args.debug);
        assert_eq!(
            args.config_path,
            std::path::PathBuf::from("config/demo.yaml")
        );
    }

    #[test]
    fn rejects_positional_config_path() {
        let result = CliArgs::try_parse_from(["autofilm", "config/demo.yaml"]);
        assert!(result.is_err());
    }

    #[test]
    fn defaults_config_path() {
        let args = CliArgs::parse_from(["autofilm"]);
        assert_eq!(
            args.config_path,
            std::path::PathBuf::from("config/config.yaml")
        );
    }

    #[test]
    fn defaults_log_path() {
        let args = CliArgs::parse_from(["autofilm"]);
        assert_eq!(args.log_path, std::path::PathBuf::from("logs"));
    }

    #[test]
    fn parses_custom_log_path() {
        let args = CliArgs::parse_from(["autofilm", "--log", "/tmp/autofilm-logs"]);
        assert_eq!(
            args.log_path,
            std::path::PathBuf::from("/tmp/autofilm-logs")
        );
    }

    #[test]
    fn defaults_timezone_to_none() {
        let args = CliArgs::parse_from(["autofilm"]);
        assert_eq!(args.timezone, None);
    }

    #[test]
    fn parses_cli_timezone_shanghai() {
        let args = CliArgs::parse_from(["autofilm", "--timezone", "Asia/Shanghai"]);
        assert_eq!(args.timezone, Some(chrono_tz::Asia::Shanghai));
    }

    #[test]
    fn parses_cli_timezone_new_york() {
        let args = CliArgs::parse_from(["autofilm", "--timezone", "America/New_York"]);
        assert_eq!(args.timezone, Some(chrono_tz::America::New_York));
    }

    #[test]
    fn parses_cli_timezone_utc() {
        let args = CliArgs::parse_from(["autofilm", "--timezone", "UTC"]);
        assert_eq!(args.timezone, Some(chrono_tz::UTC));
    }

    #[test]
    fn rejects_invalid_cli_timezone() {
        let result = CliArgs::try_parse_from(["autofilm", "--timezone", "Not/AZone"]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_version_flag() {
        let args = CliArgs::parse_from(["autofilm", "--version"]);
        assert!(args.show_version);
    }

    #[test]
    fn parses_tz_env_values() {
        let shanghai = Some(chrono_tz::Asia::Shanghai);
        assert_eq!(super::parse_tz_name("Asia/Shanghai"), shanghai);
        assert_eq!(super::parse_tz_name(" Asia/Shanghai "), shanghai);
        assert_eq!(super::parse_tz_name(":Asia/Shanghai"), shanghai);
        assert_eq!(super::parse_tz_name("UTC"), Some(chrono_tz::UTC));
        assert_eq!(
            super::parse_tz_name("Europe/London"),
            Some(chrono_tz::Europe::London)
        );
        assert_eq!(
            super::parse_tz_name("America/New_York"),
            Some(chrono_tz::America::New_York)
        );
        assert_eq!(
            super::parse_tz_name(":Asia/Tokyo"),
            Some(chrono_tz::Asia::Tokyo)
        );
    }

    #[test]
    fn ignores_empty_or_invalid_tz_env_values() {
        assert_eq!(super::parse_tz_name(""), None);
        assert_eq!(super::parse_tz_name("   "), None);
        assert_eq!(super::parse_tz_name(":"), None);
        assert_eq!(super::parse_tz_name("Not/AZone"), None);
    }
}
