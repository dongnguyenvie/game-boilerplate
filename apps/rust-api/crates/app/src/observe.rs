//! Logging and error reporting of a binary: `LOG_LEVEL`, JSON logs in production,
//! Sentry when `SENTRY_DSN` is set.

use rb_kernel_config::Config;

/// Keeps Sentry flushing until the process ends; hold it in `main`.
pub type ObservabilityGuard = rb_infra_observability::SentryGuard;

/// Installs the log subscriber and Sentry from `cfg`.
pub fn init_observability(cfg: &Config) -> Result<ObservabilityGuard, crate::AppRunError> {
    let o = &cfg.observability;
    rb_infra_observability::init_logging(&rb_infra_observability::LogOptions::for_env(
        &o.log_level,
        cfg.is_production(),
    ))
    .map_err(|e| crate::AppRunError::component("logging", e))?;
    rb_infra_observability::init_sentry(&rb_infra_observability::SentryOptions {
        dsn: o
            .sentry_dsn
            .as_ref()
            .map(|s| s.expose().clone())
            .unwrap_or_default(),
        environment: o.sentry_environment.clone(),
        release: o.sentry_release.clone(),
        traces_sample_rate: o.sentry_traces_sample_rate.map(|r| r as f32),
        production: cfg.is_production(),
    })
    .map_err(|e| crate::AppRunError::component("sentry", e))
}
