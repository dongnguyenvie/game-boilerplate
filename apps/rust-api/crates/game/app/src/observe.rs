use rb_infra_observability::{LogOptions, SentryGuard, SentryOptions, init_logging, init_sentry};

use crate::{AppError, GameConfig};

/// Logs (JSON in production) and Sentry (off without `SENTRY_DSN`). Hold the guard until exit.
pub fn init(cfg: &GameConfig) -> Result<SentryGuard, AppError> {
    let guard = init_sentry(&SentryOptions {
        dsn: cfg.sentry_dsn.clone(),
        environment: Some(cfg.env.clone()),
        release: Some(env!("CARGO_PKG_VERSION").to_owned()),
        traces_sample_rate: Some(0.0),
        production: cfg.production(),
    })
    .map_err(AppError::Observability)?;
    init_logging(&LogOptions::for_env(&cfg.log_level, cfg.production()))
        .map_err(AppError::Observability)?;
    Ok(guard)
}
