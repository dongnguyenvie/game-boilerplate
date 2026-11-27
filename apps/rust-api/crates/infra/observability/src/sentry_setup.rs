//! Error tracking: Sentry, off without a DSN.

use std::time::Duration;

/// The `SENTRY_*` settings.
#[derive(Debug, Clone, Default)]
pub struct SentryOptions {
    /// Empty = Sentry off.
    pub dsn: String,
    pub environment: Option<String>,
    pub release: Option<String>,
    /// `None` = 0.1 in production, 1 elsewhere.
    pub traces_sample_rate: Option<f32>,
    pub production: bool,
}

/// Flushes pending events when dropped (hold it in `main` until shutdown).
pub struct SentryGuard(Option<sentry::ClientInitGuard>);

impl std::fmt::Debug for SentryGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SentryGuard")
            .field("enabled", &self.0.is_some())
            .finish()
    }
}

impl SentryGuard {
    /// Whether a DSN was set.
    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }
}

/// Initialises Sentry (panic capture on, 2 s flush at drop); without a DSN it does nothing.
/// Call before the Tokio runtime starts its threads when possible (Sentry docs).
pub fn init_sentry(o: &SentryOptions) -> Result<SentryGuard, String> {
    if o.dsn.is_empty() {
        return Ok(SentryGuard(None));
    }
    // `ClientOptions::dsn` panics on a bad value; refuse it as an error instead.
    o.dsn
        .parse::<sentry::types::Dsn>()
        .map_err(|e| format!("SENTRY_DSN: {e}"))?;
    let rate = o
        .traces_sample_rate
        .unwrap_or(if o.production { 0.1 } else { 1.0 });
    let mut opts = sentry::ClientOptions::new()
        .dsn(&o.dsn)
        .traces_sample_rate(rate)
        .shutdown_timeout(Duration::from_secs(2));
    if let Some(env) = &o.environment {
        opts = opts.environment(env.clone());
    }
    if let Some(release) = &o.release {
        opts = opts.release(release.clone());
    }
    let guard = sentry::init(opts);
    Ok(SentryGuard(Some(guard)))
}

/// Reports `err` to Sentry (a no-op when Sentry is off).
pub fn capture_error(err: &(dyn std::error::Error + 'static)) {
    sentry::capture_error(err);
}

/// The `sentry-tower` layers for the axum router: a Hub per request (`NewSentryLayer`) and the
/// HTTP request data / transaction (`SentryHttpLayer`).
///
/// ```ignore
/// let router = router
///     .layer(SentryHttpLayer::new().enable_transaction())
///     .layer(NewSentryLayer::<axum::http::Request<axum::body::Body>>::new_from_top());
/// ```
pub use sentry_tower::{NewSentryLayer, SentryHttpLayer};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const DSN: &str = "https://public@localhost.invalid/1";

    // One test: `sentry::init` binds a global hub.
    #[test]
    fn sentry_defaults() {
        // off without a DSN
        let off = init_sentry(&SentryOptions::default()).unwrap();
        assert!(!off.enabled());
        assert!(format!("{off:?}").contains("false"));
        capture_error(&std::io::Error::other("ignored")); // no-op when off
        // a bad DSN is an error, not a panic
        assert!(
            init_sentry(&SentryOptions {
                dsn: "not a dsn".into(),
                ..Default::default()
            })
            .is_err()
        );
        // default trace rate: 0.1 in production, 1 elsewhere, an explicit rate wins
        let rate = |production: bool, explicit: Option<f32>| {
            let g = init_sentry(&SentryOptions {
                dsn: DSN.into(),
                production,
                traces_sample_rate: explicit,
                environment: Some("test".into()),
                release: Some("r1".into()),
            })
            .unwrap();
            assert!(g.enabled());
            let r = match g.0.as_ref().unwrap().options().traces_sampling_strategy {
                sentry::TracesSamplingStrategy::FixedRate(r) => r,
                _ => panic!("expected a fixed rate"),
            };
            let env = g.0.as_ref().unwrap().options().environment.clone();
            assert_eq!(env.as_deref(), Some("test"));
            r
        };
        assert!((rate(true, None) - 0.1).abs() < f32::EPSILON);
        assert!((rate(false, None) - 1.0).abs() < f32::EPSILON);
        assert!((rate(true, Some(0.5)) - 0.5).abs() < f32::EPSILON);
    }
}
