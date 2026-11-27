//! Tests of the metrics jobs and the shared day step: the rows go through the real
//! `daily_metrics` repository on `TEST_DATABASE_URL`, the sources, the clock and the queue are
//! fakes. Every test owns a business day far in the past, so runs never collide.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use rb_infra_queue::{EnqueueOptions, Queue, QueueError};
use rb_kernel_core::enums::AdminMetric;
use rb_kernel_core::{AppError, FixedClock};
use rb_kernel_db::{Conn, Db, DbError, Tx};
use rb_kernel_http::Guards;

use super::{
    MetricDay, MetricSource, MetricValue, Metrics, MetricsComponents, MetricsRepository,
    StoredMetric,
};
use crate::domain::jobs::MetricsBackfillPayload;
use crate::infra::PgDailyMetrics;

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// A source answering a fixed value per metric and recording `(date, snapshots)` of each call.
struct FakeSource {
    metrics: Vec<AdminMetric>,
    fail: bool,
    calls: Mutex<Vec<(String, bool)>>,
}

impl FakeSource {
    fn new(metrics: &[AdminMetric], fail: bool) -> Arc<Self> {
        Arc::new(Self {
            metrics: metrics.to_vec(),
            fail,
            calls: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl MetricSource for FakeSource {
    fn metrics(&self) -> Vec<AdminMetric> {
        self.metrics.clone()
    }
    async fn compute(
        &self,
        day: &MetricDay,
        snapshots: bool,
    ) -> Result<Vec<MetricValue>, AppError> {
        self.calls
            .lock()
            .unwrap()
            .push((day.date.clone(), snapshots));
        if self.fail {
            return Err(AppError::internal(std::io::Error::other("source down")));
        }
        Ok(self
            .metrics
            .iter()
            .map(|m| MetricValue {
                metric: *m,
                dimensions: BTreeMap::new(),
                value: 4.0,
            })
            .collect())
    }
}

#[derive(Default)]
struct FakeQueue {
    jobs: Mutex<Vec<(String, serde_json::Value, Option<String>)>>,
    fail: bool,
}

impl Queue for FakeQueue {
    fn enqueue<'a>(
        &'a self,
        name: &'a str,
        payload: serde_json::Value,
        opts: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>> {
        Box::pin(async move {
            if self.fail {
                return Err(QueueError::Payload("down".into()));
            }
            self.jobs
                .lock()
                .unwrap()
                .push((name.to_owned(), payload, opts.dedupe_id.clone()));
            Ok(opts.dedupe_id.unwrap_or_default())
        })
    }
    fn cancel<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async { Ok(()) })
    }
}

/// A repository whose emptiness is fixed, for `initial_backfill`.
struct EmptyRepo(Result<bool, ()>);

#[async_trait]
impl MetricsRepository for EmptyRepo {
    async fn range(
        &self,
        _: Conn<'_>,
        _: &[String],
        _: &str,
        _: &str,
    ) -> Result<Vec<StoredMetric>, DbError> {
        Ok(Vec::new())
    }
    async fn replace_day(
        &self,
        _: &mut Tx<'_>,
        _: &str,
        _: &[String],
        _: &[StoredMetric],
        _: chrono::DateTime<Utc>,
    ) -> Result<(), DbError> {
        Ok(())
    }
    async fn metrics_empty(&self, _: Conn<'_>) -> Result<bool, DbError> {
        self.0.map_err(|()| crate::infra::db_failure())
    }
}

fn metrics(
    db: Db,
    repo: Arc<dyn MetricsRepository>,
    sources: Vec<Arc<dyn MetricSource>>,
    queue: Arc<dyn Queue>,
    year: i32,
) -> Metrics {
    // Noon UTC on 10 March of `year` is 19:00 in the product zone: yesterday is the 9th.
    let clock = Arc::new(FixedClock::new(
        Utc.with_ymd_and_hms(year, 3, 10, 12, 0, 0).unwrap(),
    ));
    Metrics::new(MetricsComponents {
        repo,
        sources,
        db,
        clock,
        jobs: queue,
        guards: Arc::new(Guards::new()),
    })
}

async fn clean(db: &Db, year: i32) {
    crate::infra::clean_year(db, year).await;
}

async fn stored(db: &Db, names: &[&str], from: &str, to: &str) -> Vec<StoredMetric> {
    let names: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
    PgDailyMetrics
        .range(db.conn(), &names, from, to)
        .await
        .unwrap()
}

#[tokio::test]
async fn compute_day_rules() {
    let Some(db) = rb_kernel_testkit::db() else {
        return;
    };
    clean(&db, 1931).await;
    let ok = FakeSource::new(&[AdminMetric::SignUps, AdminMetric::Dau], false);
    let bad = FakeSource::new(&[AdminMetric::OnboardingCompletions], true);
    let m = metrics(
        db.clone(),
        Arc::new(PgDailyMetrics),
        vec![bad.clone(), ok.clone()],
        Arc::new(FakeQueue::default()),
        1931,
    );
    // Without snapshots: the snapshot metric is skipped; the failing source does not stop the
    // other, and its error comes back after the rows were stored.
    let err = m.compute_day("1931-03-09", false).await.unwrap_err();
    assert!(err.to_string().contains("source down"), "{err}");
    let rows = stored(
        &db,
        &["SIGN_UPS", "DAU", "ONBOARDING_COMPLETIONS"],
        "1931-03-09",
        "1931-03-09",
    )
    .await;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].metric.as_str(), rows[0].value), ("SIGN_UPS", 4.0));

    // With snapshots both metrics of the working source are stored; a rerun replaces, never
    // duplicates.
    for _ in 0..2 {
        let _ = m.compute_day("1931-03-09", true).await;
    }
    let rows = stored(&db, &["SIGN_UPS", "DAU"], "1931-03-09", "1931-03-09").await;
    assert_eq!(rows.len(), 2);
    // A malformed date is an internal error and stores nothing.
    assert!(m.compute_day("not-a-date", true).await.is_err());
}

#[tokio::test]
async fn metrics_daily_job() {
    let Some(db) = rb_kernel_testkit::db() else {
        return;
    };
    clean(&db, 1932).await;
    let src = FakeSource::new(&[AdminMetric::SignUps, AdminMetric::Dau], false);
    let m = metrics(
        db.clone(),
        Arc::new(PgDailyMetrics),
        vec![src.clone()],
        Arc::new(FakeQueue::default()),
        1932,
    );
    m.run_metrics_daily().await.unwrap();
    assert_eq!(
        *src.calls.lock().unwrap(),
        [
            ("1932-03-09".to_owned(), true),
            ("1932-03-08".to_owned(), false)
        ]
    );
    let snap = || async { stored(&db, &["SIGN_UPS", "DAU"], "1932-03-01", "1932-03-31").await };
    let first = snap().await;
    // Yesterday has both metrics; the day before has only the event metric.
    assert_eq!(first.iter().filter(|r| r.date == "1932-03-09").count(), 2);
    let before: Vec<_> = first.iter().filter(|r| r.date == "1932-03-08").collect();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].metric, "SIGN_UPS");
    // A second run changes nothing.
    m.run_metrics_daily().await.unwrap();
    assert_eq!(snap().await.len(), first.len());
}

#[tokio::test]
async fn metrics_backfill_job() {
    let Some(db) = rb_kernel_testkit::db() else {
        return;
    };
    clean(&db, 1933).await;
    let src = FakeSource::new(&[AdminMetric::SignUps, AdminMetric::Dau], false);
    let m = metrics(
        db.clone(),
        Arc::new(PgDailyMetrics),
        vec![src.clone()],
        Arc::new(FakeQueue::default()),
        1933,
    );
    m.run_metrics_backfill(MetricsBackfillPayload { days: 3 })
        .await
        .unwrap();
    // Oldest first, snapshots only for yesterday.
    assert_eq!(
        *src.calls.lock().unwrap(),
        [
            ("1933-03-07".to_owned(), false),
            ("1933-03-08".to_owned(), false),
            ("1933-03-09".to_owned(), true),
        ]
    );
    let rows = stored(&db, &["SIGN_UPS", "DAU"], "1933-03-01", "1933-03-31").await;
    assert_eq!(rows.iter().filter(|r| r.metric == "DAU").count(), 1);
    assert_eq!(rows.iter().filter(|r| r.metric == "SIGN_UPS").count(), 3);

    // days <= 0 takes the default of 90 days.
    src.calls.lock().unwrap().clear();
    m.run_metrics_backfill(MetricsBackfillPayload { days: 0 })
        .await
        .unwrap();
    let calls = src.calls.lock().unwrap();
    assert_eq!(calls.len(), 90);
    assert_eq!(calls.last().unwrap(), &("1933-03-09".to_owned(), true));
}

#[tokio::test]
async fn initial_backfill_rules() {
    let Some(db) = rb_kernel_testkit::db() else {
        return;
    };
    let run = |repo: EmptyRepo, fail: bool| {
        let queue = Arc::new(FakeQueue {
            fail,
            ..Default::default()
        });
        let m = metrics(db.clone(), Arc::new(repo), Vec::new(), queue.clone(), 1934);
        async move {
            m.initial_backfill().await;
            queue.jobs.lock().unwrap().clone()
        }
    };
    // Empty table: one 90-day backfill with the dedupe id.
    let jobs = run(EmptyRepo(Ok(true)), false).await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0, crate::domain::jobs::METRICS_BACKFILL);
    assert_eq!(jobs[0].1, serde_json::json!({ "days": 90 }));
    assert_eq!(
        jobs[0].2.as_deref(),
        Some(crate::domain::jobs::INITIAL_BACKFILL_ID)
    );
    // Rows exist: nothing queued. A failing check or enqueue is logged, never fatal.
    assert!(run(EmptyRepo(Ok(false)), false).await.is_empty());
    assert!(run(EmptyRepo(Err(())), false).await.is_empty());
    assert!(run(EmptyRepo(Ok(true)), true).await.is_empty());
}
