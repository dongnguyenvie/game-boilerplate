use std::sync::Arc;

use rb_game_host::DebugLogs;
use rb_infra_observability::{LogOptions, SentryGuard, SentryOptions, init_logging, init_sentry};

use crate::{AppError, GameConfig};

/// Log events the agent debug ring keeps (`docs/debug.md`).
#[cfg(feature = "agent-debug")]
const RING_CAP: usize = 5000;

#[cfg(feature = "agent-debug")]
static RING: std::sync::OnceLock<rb_infra_observability::LogRing> = std::sync::OnceLock::new();

/// Logs (JSON in production) and Sentry (off without `SENTRY_DSN`). Hold the guard until exit.
/// With the `agent-debug` feature, logs also go to an in-memory ring for `/debug/logs`.
pub fn init(cfg: &GameConfig) -> Result<SentryGuard, AppError> {
    let guard = init_sentry(&SentryOptions {
        dsn: cfg.sentry_dsn.clone(),
        environment: Some(cfg.env.clone()),
        release: Some(env!("CARGO_PKG_VERSION").to_owned()),
        traces_sample_rate: Some(0.0),
        production: cfg.production(),
    })
    .map_err(AppError::Observability)?;
    #[allow(unused_mut)]
    let mut opts = LogOptions::for_env(&cfg.log_level, cfg.production());
    #[cfg(feature = "agent-debug")]
    {
        opts.ring = Some(
            RING.get_or_init(|| rb_infra_observability::LogRing::new(RING_CAP))
                .clone(),
        );
    }
    init_logging(&opts).map_err(AppError::Observability)?;
    #[cfg(feature = "agent-debug")]
    tracing::warn!("agent debug build: /debug/logs and /debug/rooms are on the admin port");
    Ok(guard)
}

#[cfg(feature = "agent-debug")]
struct Ring(rb_infra_observability::LogRing);

#[cfg(feature = "agent-debug")]
impl DebugLogs for Ring {
    fn logs_json(&self, since: u64, q: Option<&str>, limit: usize) -> String {
        let mut s = self.0.query_json(since, q, limit).to_string();
        s.push('\n');
        s
    }
}

/// The `/debug/logs` source: `Some` only in an `agent-debug` build, after [`init`].
pub fn debug_logs() -> Option<Arc<dyn DebugLogs>> {
    #[cfg(feature = "agent-debug")]
    if let Some(r) = RING.get() {
        return Some(Arc::new(Ring(r.clone())));
    }
    None
}
