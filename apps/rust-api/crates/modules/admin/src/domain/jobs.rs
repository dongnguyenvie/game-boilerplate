//! Job names of the admin module (`<module>.<job-kebab>`) and their payloads.
//! The queue allows no dot in the job part (`validate_name`), so the dot after `metrics` is a
//! hyphen.

use serde::{Deserialize, Serialize};

/// `admin.metrics-daily`: scheduled (`10 17 * * *`, UTC = 00:10 in UTC+7), no payload.
pub const METRICS_DAILY: &str = "admin.metrics-daily";
/// `admin.metrics-backfill`: queued once at boot when `daily_metrics` is empty.
pub const METRICS_BACKFILL: &str = "admin.metrics-backfill";
/// Schedule id of the nightly job (a shipped id never changes).
pub const METRICS_DAILY_SCHEDULE: &str = "admin-metrics-daily";
/// The cron of [`METRICS_DAILY`], UTC.
pub const METRICS_DAILY_CRON: &str = "10 17 * * *";
/// Dedupes the start-up backfill while it waits.
pub const INITIAL_BACKFILL_ID: &str = "admin-metrics-backfill-initial";

/// The payload of [`METRICS_BACKFILL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricsBackfillPayload {
    #[serde(default)]
    pub days: i64,
}
