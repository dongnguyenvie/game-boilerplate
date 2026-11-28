//! Logs: `tracing-subscriber` to stdout (JSON handler at `LOG_LEVEL`).

use tracing_subscriber::EnvFilter;

use crate::log_ring::LogRing;
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

/// Output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// One JSON object per line (production).
    Json,
    /// Human readable (development).
    Pretty,
}

/// What `LOG_LEVEL` and the environment ask for.
#[derive(Debug, Clone)]
pub struct LogOptions {
    /// `debug`, `info`, `warn` or `error`; anything else is `info`.
    pub level: String,
    pub format: LogFormat,
    /// Also keep the events in this ring (agent debug builds only, `docs/debug.md`).
    pub ring: Option<LogRing>,
}

impl LogOptions {
    /// JSON when `production`, pretty otherwise.
    pub fn for_env(level: &str, production: bool) -> Self {
        Self {
            level: level.to_owned(),
            format: if production {
                LogFormat::Json
            } else {
                LogFormat::Pretty
            },
            ring: None,
        }
    }
}

fn level_directive(level: &str) -> &'static str {
    match level.to_ascii_lowercase().as_str() {
        "debug" => "debug",
        "warn" => "warn",
        "error" => "error",
        _ => "info",
    }
}

/// Installs the global subscriber. `RUST_LOG`, when set, replaces the level.
/// Fails when a subscriber is already installed.
pub fn init_logging(o: &LogOptions) -> Result<(), String> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(level_directive(&o.level)));
    let registry = tracing_subscriber::registry()
        .with(filter)
        .with(o.ring.as_ref().map(LogRing::layer));
    match o.format {
        LogFormat::Json => registry
            .with(
                fmt::layer()
                    .json()
                    .flatten_event(true)
                    .with_current_span(true)
                    .with_span_list(false),
            )
            .try_init(),
        LogFormat::Pretty => registry.with(fmt::layer().pretty()).try_init(),
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn level_maps_and_unknown_is_info() {
        assert_eq!(level_directive("debug"), "debug");
        assert_eq!(level_directive("INFO"), "info");
        assert_eq!(level_directive("Warn"), "warn");
        assert_eq!(level_directive("error"), "error");
        assert_eq!(level_directive("trace"), "info");
        assert_eq!(level_directive(""), "info");
        assert_eq!(level_directive("loud"), "info");
    }

    #[test]
    fn format_follows_environment() {
        assert_eq!(LogOptions::for_env("info", true).format, LogFormat::Json);
        assert_eq!(
            LogOptions::for_env("debug", false).format,
            LogFormat::Pretty
        );
        assert_eq!(LogOptions::for_env("warn", true).level, "warn");
    }

    /// Child half: installs the JSON logger and writes events; run by `production_logs_json_lines`.
    #[test]
    fn json_child() {
        if std::env::var("RB_LOG_CHILD").is_err() {
            return;
        }
        let level = std::env::var("RB_LOG_LEVEL").unwrap_or_default();
        init_logging(&LogOptions::for_env(&level, true)).unwrap();
        assert!(
            init_logging(&LogOptions::for_env(&level, true)).is_err(),
            "second init refused"
        );
        tracing::debug!("child-debug");
        tracing::info!(user = 7, "child-info");
        tracing::warn!("child-warn");
    }

    fn child(level: &str) -> Vec<serde_json::Value> {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logging::tests::json_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("RB_LOG_CHILD", "1")
            .env("RB_LOG_LEVEL", level)
            .env_remove("RUST_LOG")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            // the harness prints `test name ... ` before the first line
            .filter_map(|l| l.find('{').map(|i| &l[i..]))
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e}")))
            .collect()
    }

    #[test]
    fn production_logs_json_lines() {
        let lines = child("info");
        let msgs: Vec<&str> = lines
            .iter()
            .map(|l| l["message"].as_str().unwrap_or(""))
            .collect();
        assert!(
            msgs.contains(&"child-info") && msgs.contains(&"child-warn"),
            "{msgs:?}"
        );
        assert!(
            !msgs.contains(&"child-debug"),
            "debug is below info: {msgs:?}"
        );
        let info = lines.iter().find(|l| l["message"] == "child-info").unwrap();
        assert_eq!(info["level"], "INFO");
        assert_eq!(info["user"], 7, "fields are flattened into the object");
        // an unknown level is info; debug turns debug on; error hides warn
        assert!(!child("loud").iter().any(|l| l["message"] == "child-debug"));
        assert!(child("debug").iter().any(|l| l["message"] == "child-debug"));
        assert!(!child("error").iter().any(|l| l["message"] == "child-warn"));
    }
}
