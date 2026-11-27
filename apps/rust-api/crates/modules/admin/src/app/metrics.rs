//! The metrics dashboard of the admin module: the types the use cases share, the
//! consumer trait of the modules that own the counts, and [`Metrics`], the state of `adminMetrics`
//! and of the two jobs. It is kept apart from [`super::UseCases`] so the staff-account phases that
//! run beside this one edit different files.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use rb_infra_queue::Queue;
use rb_kernel_core::enums::{AdminMetric, DevicePlatform, MetricAggregation};
use rb_kernel_core::{AppError, Clock};
use rb_kernel_db::{Conn, Db, DbError, Tx};
use rb_kernel_http::{GuardState, Guards};

/// The zone of the business days (UTC+7, no daylight saving).
pub const METRICS_TIME_ZONE: &str = "Asia/Ho_Chi_Minh";
/// The longest `adminMetrics` range, inclusive.
pub const METRICS_MAX_RANGE_DAYS: i64 = 366;
/// The default length of the backfill job.
pub const METRICS_BACKFILL_DAYS: i64 = 90;
const ZONE_OFFSET_SECONDS: i32 = 7 * 3600;
pub(super) const DATE_LAYOUT: &str = "%Y-%m-%d";

/// One business day: its date `YYYY-MM-DD` in the product zone and the UTC instants that
/// bound it, end exclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricDay {
    pub date: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// One aggregate: `dimensions` is empty for the metric's total (`platform` → `IOS`, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct MetricValue {
    pub metric: AdminMetric,
    pub dimensions: BTreeMap<String, String>,
    pub value: f64,
}

/// Computes the counts of the metrics a module owns. A module not ported yet answers with a no-op
/// source in `rb_app::adapters`.
#[async_trait]
pub trait MetricSource: Send + Sync {
    /// What `compute` returns; the nightly job replaces those rows of the day.
    fn metrics(&self) -> Vec<AdminMetric>;
    /// Measures `day`. Snapshot metrics (DAU, WAU, MAU) are returned only when `snapshots` is
    /// true: they can only be measured for the day that just ended.
    async fn compute(&self, day: &MetricDay, snapshots: bool)
    -> Result<Vec<MetricValue>, AppError>;
}

/// One stored daily aggregate.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredMetric {
    pub date: String,
    pub metric: String,
    pub dimension_key: String,
    pub dimensions: BTreeMap<String, String>,
    pub value: f64,
}

/// The storage of `daily_metrics`.
#[async_trait]
pub trait MetricsRepository: Send + Sync {
    /// The rows of `metrics` with date in `[from, to]` (`YYYY-MM-DD`).
    async fn range(
        &self,
        conn: Conn<'_>,
        metrics: &[String],
        from: &str,
        to: &str,
    ) -> Result<Vec<StoredMetric>, DbError>;
    /// Deletes the rows of `metrics` on `date` and inserts `rows`, on the transaction given.
    async fn replace_day(
        &self,
        tx: &mut Tx<'_>,
        date: &str,
        metrics: &[String],
        rows: &[StoredMetric],
        at: DateTime<Utc>,
    ) -> Result<(), DbError>;
    /// Whether `daily_metrics` has no row at all (the start-up backfill).
    async fn metrics_empty(&self, conn: Conn<'_>) -> Result<bool, DbError>;
}

/// What [`Metrics`] is built on.
pub struct MetricsComponents {
    pub repo: Arc<dyn MetricsRepository>,
    pub sources: Vec<Arc<dyn MetricSource>>,
    pub db: Db,
    pub clock: Arc<dyn Clock>,
    pub jobs: Arc<dyn Queue>,
    pub guards: Arc<Guards>,
}

/// The use cases of the metrics dashboard and its jobs on their shared components.
pub struct Metrics {
    pub(super) repo: Arc<dyn MetricsRepository>,
    pub(super) sources: Vec<Arc<dyn MetricSource>>,
    pub(super) db: Db,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) jobs: Arc<dyn Queue>,
    guards: Arc<Guards>,
}

impl Metrics {
    /// Binds the use cases to their components.
    pub fn new(c: MetricsComponents) -> Self {
        Self {
            repo: c.repo,
            sources: c.sources,
            db: c.db,
            clock: c.clock,
            jobs: c.jobs,
            guards: c.guards,
        }
    }
}

/// Gives the `AdminAuth` extractor the guards of `Deps`.
impl GuardState for Metrics {
    fn guards(&self) -> &Guards {
        &self.guards
    }
}

/// The input of `adminMetrics`.
#[derive(Debug, Clone)]
pub struct MetricsQuery {
    pub from: String,
    pub to: String,
    pub metrics: Vec<AdminMetric>,
    pub platform: Option<DevicePlatform>,
}

/// One day of a series.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricPoint {
    pub date: String,
    pub value: f64,
}

/// One dimension of a metric.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricSeries {
    pub dimension_key: String,
    pub dimensions: BTreeMap<String, String>,
    pub primary: bool,
    pub value: f64,
    pub previous_value: f64,
    pub points: Vec<MetricPoint>,
}

/// One requested metric.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricResult {
    pub metric: AdminMetric,
    pub aggregation: MetricAggregation,
    pub platform_applied: bool,
    pub series: Vec<MetricSeries>,
}

/// The result of `adminMetrics`.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricsReport {
    pub time_zone: String,
    pub from: String,
    pub to: String,
    pub previous_from: String,
    pub previous_to: String,
    pub metrics: Vec<MetricResult>,
}

/// Aggregation of each metric's daily values into a KPI tile.
pub fn aggregation_of(m: AdminMetric) -> MetricAggregation {
    match m {
        AdminMetric::Dau => MetricAggregation::Average,
        AdminMetric::Wau | AdminMetric::Mau => MetricAggregation::Last,
        AdminMetric::SignUps | AdminMetric::OnboardingCompletions => MetricAggregation::Sum,
    }
}

/// Snapshot metrics can only be measured for the day that just ended.
pub(super) fn is_snapshot(m: AdminMetric) -> bool {
    matches!(m, AdminMetric::Dau | AdminMetric::Wau | AdminMetric::Mau)
}

/// The metrics the platform filter applies to.
pub(super) fn has_platform(m: AdminMetric) -> bool {
    matches!(m, AdminMetric::Dau | AdminMetric::SignUps)
}

/// The business day of an instant, in the product zone.
pub(super) fn zone_date(at: DateTime<Utc>) -> NaiveDate {
    (at + chrono::Duration::seconds(ZONE_OFFSET_SECONDS.into())).date_naive()
}

/// The UTC bounds of a business day: midnight to midnight in the product zone (a fixed offset,
/// so a day is always 24 hours).
pub(super) fn day_of(date: NaiveDate) -> MetricDay {
    let start = date.and_time(NaiveTime::MIN).and_utc()
        - chrono::Duration::seconds(ZONE_OFFSET_SECONDS.into());
    MetricDay {
        date: date.format(DATE_LAYOUT).to_string(),
        start,
        end: start + chrono::Duration::days(1),
    }
}

/// The canonical `name:value|name:value` in name order; empty for a total.
pub fn dimension_key(dims: &BTreeMap<String, String>) -> String {
    dims.iter()
        .map(|(n, v)| format!("{n}:{v}"))
        .collect::<Vec<_>>()
        .join("|")
}

pub(super) fn dimensions_of(key: &str) -> BTreeMap<String, String> {
    if key.is_empty() {
        return BTreeMap::new();
    }
    key.split('|')
        .map(|pair| {
            let (n, v) = pair.split_once(':').unwrap_or((pair, ""));
            (n.to_owned(), v.to_owned())
        })
        .collect()
}

/// Every date from `from` to `to`, inclusive.
pub(super) fn date_range(from: NaiveDate, to: NaiveDate) -> Vec<String> {
    from.iter_days()
        .take_while(|d| *d <= to)
        .map(|d| d.format(DATE_LAYOUT).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn dimension_keys() {
        let mut d = BTreeMap::new();
        assert_eq!(dimension_key(&d), "");
        assert!(dimensions_of("").is_empty());
        d.insert("platform".to_owned(), "IOS".to_owned());
        d.insert("channel".to_owned(), "organic".to_owned());
        let key = dimension_key(&d);
        assert_eq!(key, "channel:organic|platform:IOS");
        assert_eq!(dimensions_of(&key), d);
    }

    #[test]
    fn business_day_bounds() {
        let day = day_of(NaiveDate::from_ymd_opt(2026, 11, 8).unwrap());
        assert_eq!(day.date, "2026-11-08");
        assert_eq!(
            day.start,
            Utc.with_ymd_and_hms(2026, 11, 7, 17, 0, 0).unwrap()
        );
        assert_eq!(
            day.end,
            Utc.with_ymd_and_hms(2026, 11, 8, 17, 0, 0).unwrap()
        );
        // 16:59 UTC is still the day, 17:00 UTC is the next one
        let at = |h, m| Utc.with_ymd_and_hms(2026, 11, 8, h, m, 0).unwrap();
        assert_eq!(zone_date(at(16, 59)).to_string(), "2026-11-08");
        assert_eq!(zone_date(at(17, 0)).to_string(), "2026-11-09");
        assert_eq!(date_range(day_start_date(), day_start_date()).len(), 1);
    }

    fn day_start_date() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 8).unwrap()
    }

    #[test]
    fn aggregation_table() {
        use AdminMetric as M;
        use MetricAggregation as A;
        let go = [
            (M::Dau, A::Average),
            (M::Wau, A::Last),
            (M::Mau, A::Last),
            (M::SignUps, A::Sum),
            (M::OnboardingCompletions, A::Sum),
        ];
        assert_eq!(go.len(), AdminMetric::ALL.len());
        for (m, a) in go {
            assert_eq!(aggregation_of(m), a, "{m:?}");
        }
        // snapshot and platform sets
        for m in AdminMetric::ALL {
            assert_eq!(is_snapshot(*m), matches!(m, M::Dau | M::Wau | M::Mau));
            assert_eq!(has_platform(*m), matches!(m, M::Dau | M::SignUps));
        }
    }
}
