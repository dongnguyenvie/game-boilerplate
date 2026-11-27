//! Admin flow tests on the booted app (memory drivers, a Postgres migrated by
//! `rb_bin_cli migrate` through `TEST_DATABASE_URL`, skipped when unset): sign-in with a stored
//! Argon2id hash, the metrics jobs against `daily_metrics`, and the audit rows' transaction. The
//! HTTP matrix lives in `admin_http.rs`; the shared harness in `admin_common`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod admin_common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use admin_common::*;
use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use rb_infra_audit::AuditEvent;
use rb_infra_queue::{BoxFuture, EnqueueOptions, Queue, QueueError};
use rb_kernel_core::enums::AdminMetric;
use rb_kernel_core::{AppError, FixedClock};
use rb_mod_admin::app::{MetricDay, MetricSource, MetricValue, Metrics, MetricsComponents};
use rb_mod_admin::domain::jobs::{INITIAL_BACKFILL_ID, METRICS_BACKFILL, MetricsBackfillPayload};
use rb_mod_admin::infra::PgDailyMetrics;
use serde_json::json;

macro_rules! app {
    () => {
        match app().await {
            Some(a) => a,
            None => {
                eprintln!("skipped: set TEST_DATABASE_URL (after `rb_bin_cli migrate`)");
                return;
            }
        }
    };
}

/// Argon2id hash `Correct-Horse-Battery-1` with the default Argon2id params, a fixed hash kept to
/// check that stored hashes keep verifying.
const GO_HASH: &str = "$argon2id$v=19$m=65536,t=3,p=4$Vs+oLV1XgF/C5cm1Du6sJA$0f7M9JMau98G4hSWpjTQTw5yljj/h4zg45lT97wHsgg";

#[tokio::test]
async fn go_hashed_password_signs_in_through_totp_to_an_authorized_call() {
    let a = app!();
    let email = rb_kernel_testkit::email("staff-gohash");
    let secret = rb_mod_admin::domain::totp::new_totp_secret();
    let enc = a.rt.deps.cipher.encrypt(&secret).unwrap();
    let id =
        rb_kernel_testkit::seed_staff(&a.rt.deps.db, &email, "admin", GO_HASH, Some(&enc)).await;
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/sign-in",
            None,
            body(json!({"email": email, "password": PASSWORD})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["totpRequired"], true);
    assert_eq!(r.body["totpSetupRequired"], false);
    let ch = r.body["challengeId"].as_str().unwrap().to_owned();
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/totp/verify",
            None,
            body(json!({"challengeId": ch, "code": App::code(&secret, 0)})),
        )
        .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["admin"]["id"], id);
    let access = r.body["accessToken"].as_str().unwrap().to_owned();
    let me = a.call("GET", "/v1/admin/me", Some(&access), None).await;
    assert_eq!(me.status, 200, "{:?}", me.body);
    assert_eq!(me.body["admin"]["email"], email);
    // a wrong password for the same hash is refused
    let r = a
        .call(
            "POST",
            "/v1/admin/auth/sign-in",
            None,
            body(json!({"email": email, "password": "Wrong-Horse-Battery-1"})),
        )
        .await;
    assert_eq!((r.status, r.code()), (401, "INVALID_CREDENTIALS"));
}

// ---- audit ----------------------------------------------------------------------------------

fn action(actor: &str, name: &str, entity: &str) -> AuditEvent {
    AuditEvent {
        id: None,
        actor_id: Some(actor.parse().unwrap()),
        action: name.to_owned(),
        entity_type: "admin_account".to_owned(),
        entity_id: Some(entity.to_owned()),
        target_user_id: None,
        request_id: None,
        before_state: None,
        after_state: Some(json!({"status": "x"})),
        actor_ip: Some("203.0.113.9".to_owned()),
        user_agent: Some("rb-test".to_owned()),
        created_at: None,
    }
}

async fn audit_count(a: &App, entity: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM admin_audit_events WHERE entity_id = $1")
        .bind(entity)
        .fetch_one(a.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn audit_row_lives_and_dies_with_its_transaction() {
    let a = app!();
    let actor = a.staff("admin").await;
    let rec = a.rt.deps.audit.clone();
    let entity = rb_kernel_core::ids::new_string();
    // rolled back: no row
    let mut tx = a.rt.deps.db.begin().await.unwrap();
    rec.write(&mut tx, action(&actor.id, "admin.disable", &entity))
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(audit_count(&a, &entity).await, 0);
    // committed: one row, ip and user agent stored hashed, not raw
    let mut tx = a.rt.deps.db.begin().await.unwrap();
    rec.write(&mut tx, action(&actor.id, "admin.disable", &entity))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(audit_count(&a, &entity).await, 1);
    let (ip, ua): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT actor_ip_hash, user_agent_hash FROM admin_audit_events WHERE entity_id = $1",
    )
    .bind(&entity)
    .fetch_one(a.pool())
    .await
    .unwrap();
    assert!(ip.is_some_and(|v| !v.contains("203.0.113.9")));
    assert!(ua.is_some_and(|v| v != "rb-test"));
}

#[tokio::test]
async fn refused_account_change_leaves_no_audit_row() {
    let a = app!();
    let admin = a.staff("admin").await;
    let _other = a.staff("admin").await;
    let before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_events WHERE actor_id = $1::uuid AND action = 'admin.create'",
    )
    .bind(&admin.id)
    .fetch_one(a.pool())
    .await
    .unwrap();
    // the email is taken (the actor's own): the create fails and writes nothing
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": admin.email, "role": "moderator"})),
        )
        .await;
    assert_eq!((r.status, r.code()), (409, "EMAIL_IN_USE"), "{:?}", r.body);
    let after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_events WHERE actor_id = $1::uuid AND action = 'admin.create'",
    )
    .bind(&admin.id)
    .fetch_one(a.pool())
    .await
    .unwrap();
    assert_eq!(before, after);
    // a successful one writes exactly one
    let email = rb_kernel_testkit::email("audited");
    let r = a
        .call(
            "POST",
            "/v1/admin/accounts",
            Some(&admin.token),
            body(json!({"email": email, "role": "moderator"})),
        )
        .await;
    assert_eq!(r.status, 201, "{:?}", r.body);
    let id = r.body["account"]["id"].as_str().unwrap();
    assert_eq!(audit_count(&a, id).await, 1);
}

// ---- metrics jobs ---------------------------------------------------------------------------

/// Records the enqueues instead of running them.
#[derive(Default)]
struct RecQueue {
    jobs: Mutex<Vec<(String, serde_json::Value, EnqueueOptions)>>,
    fail: Mutex<bool>,
}

impl Queue for RecQueue {
    fn enqueue<'a>(
        &'a self,
        name: &'a str,
        payload: serde_json::Value,
        opts: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>> {
        Box::pin(async move {
            if *self.fail.lock().unwrap() {
                return Err(QueueError::Payload("down".into()));
            }
            let id = opts.dedupe_id.clone().unwrap_or_default();
            self.jobs
                .lock()
                .unwrap()
                .push((name.to_owned(), payload, opts));
            Ok(id)
        })
    }
    fn cancel<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async { Ok(()) })
    }
}

/// One event metric (SIGN_UPS), one snapshot (DAU); the value is the day's day-of-month, so a
/// rewrite of another day is visible. `fail` makes the source error.
struct Src {
    fail: bool,
    metrics: Vec<AdminMetric>,
    seen: Mutex<Vec<(String, bool)>>,
}

impl Src {
    fn new(metrics: Vec<AdminMetric>, fail: bool) -> Arc<Self> {
        Arc::new(Self {
            fail,
            metrics,
            seen: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl MetricSource for Src {
    fn metrics(&self) -> Vec<AdminMetric> {
        self.metrics.clone()
    }
    async fn compute(
        &self,
        day: &MetricDay,
        snapshots: bool,
    ) -> Result<Vec<MetricValue>, AppError> {
        self.seen
            .lock()
            .unwrap()
            .push((day.date.clone(), snapshots));
        if self.fail {
            return Err(AppError::internal(std::io::Error::other("source down")));
        }
        let n: f64 = day.date[8..].parse().unwrap();
        let mut out = Vec::new();
        for m in &self.metrics {
            if matches!(m, AdminMetric::Dau) && !snapshots {
                continue;
            }
            out.push(MetricValue {
                metric: *m,
                dimensions: BTreeMap::new(),
                value: n,
            });
        }
        Ok(out)
    }
}

async fn rows(a: &App, metric: &str) -> BTreeMap<String, f64> {
    let r: Vec<(String, f64)> = sqlx::query_as(
        "SELECT to_char(date, 'YYYY-MM-DD'), value FROM daily_metrics WHERE metric = $1 ORDER BY date",
    )
    .bind(metric)
    .fetch_all(a.pool())
    .await
    .unwrap();
    r.into_iter().collect()
}

fn metrics(a: &App, srcs: Vec<Arc<dyn MetricSource>>, q: Arc<RecQueue>) -> Metrics {
    // 2030-03-10 12:00 UTC = 19:00 in UTC+7, so "yesterday" is 2030-03-09.
    let clock = Arc::new(FixedClock::new(
        Utc.with_ymd_and_hms(2030, 3, 10, 12, 0, 0).unwrap(),
    ));
    Metrics::new(MetricsComponents {
        repo: Arc::new(PgDailyMetrics),
        sources: srcs,
        db: a.rt.deps.db.clone(),
        clock,
        jobs: q,
        guards: a.rt.deps.guards.clone(),
    })
}

// All `daily_metrics` rows are shared state (the start-up backfill reads "empty"), so the metrics
// scenarios run in one test, one after the other.
#[tokio::test]
async fn metrics_jobs_daily_backfill_and_initial_backfill() {
    let a = app!();
    sqlx::query("DELETE FROM daily_metrics")
        .execute(a.pool())
        .await
        .unwrap();
    let q = Arc::new(RecQueue::default());
    let src = Src::new(vec![AdminMetric::SignUps, AdminMetric::Dau], false);
    let m = metrics(&a, vec![src.clone()], q.clone());

    // initial backfill: empty table queues one 90-day job with the dedupe id
    m.initial_backfill().await;
    {
        let jobs = q.jobs.lock().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].0, METRICS_BACKFILL);
        assert_eq!(jobs[0].1, json!({"days": 90}));
        assert_eq!(jobs[0].2.dedupe_id.as_deref(), Some(INITIAL_BACKFILL_ID));
    }

    // daily: yesterday with snapshots, the day before without; a second run changes nothing
    m.run_metrics_daily().await.unwrap();
    assert_eq!(
        src.seen.lock().unwrap().clone(),
        vec![
            ("2030-03-09".to_owned(), true),
            ("2030-03-08".to_owned(), false)
        ]
    );
    let signups = rows(&a, "SIGN_UPS").await;
    assert_eq!(signups.len(), 2);
    assert_eq!(signups["2030-03-09"], 9.0);
    assert_eq!(signups["2030-03-08"], 8.0);
    let dau = rows(&a, "DAU").await;
    assert_eq!(dau.keys().collect::<Vec<_>>(), vec!["2030-03-09"]);
    m.run_metrics_daily().await.unwrap();
    assert_eq!(rows(&a, "SIGN_UPS").await, signups);
    assert_eq!(rows(&a, "DAU").await, dau);

    // not empty any more: no new backfill is queued
    m.initial_backfill().await;
    assert_eq!(q.jobs.lock().unwrap().len(), 1);

    // backfill: days oldest first, snapshots only for yesterday; days <= 0 means 90
    src.seen.lock().unwrap().clear();
    m.run_metrics_backfill(MetricsBackfillPayload { days: 3 })
        .await
        .unwrap();
    assert_eq!(
        src.seen.lock().unwrap().clone(),
        vec![
            ("2030-03-07".to_owned(), false),
            ("2030-03-08".to_owned(), false),
            ("2030-03-09".to_owned(), true)
        ]
    );
    assert_eq!(rows(&a, "SIGN_UPS").await.len(), 3);
    src.seen.lock().unwrap().clear();
    m.run_metrics_backfill(MetricsBackfillPayload { days: 0 })
        .await
        .unwrap();
    let seen = src.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 90);
    assert_eq!(seen[0].0, "2029-12-10");
    assert!(seen[89].1 && seen[..89].iter().all(|(_, s)| !s));
    assert_eq!(rows(&a, "SIGN_UPS").await.len(), 90);

    // one failing source: the others still store, the job fails (so the queue retries)
    sqlx::query("DELETE FROM daily_metrics")
        .execute(a.pool())
        .await
        .unwrap();
    let bad = Src::new(vec![AdminMetric::OnboardingCompletions], true);
    let good = Src::new(vec![AdminMetric::SignUps], false);
    let m2 = metrics(&a, vec![bad, good], q.clone());
    assert!(m2.run_metrics_daily().await.is_err());
    assert_eq!(rows(&a, "SIGN_UPS").await.len(), 1);
    assert!(rows(&a, "ONBOARDING_COMPLETIONS").await.is_empty());

    // a failing enqueue is logged, never fatal
    sqlx::query("DELETE FROM daily_metrics")
        .execute(a.pool())
        .await
        .unwrap();
    *q.fail.lock().unwrap() = true;
    m.initial_backfill().await;
    assert_eq!(q.jobs.lock().unwrap().len(), 1);

    sqlx::query("DELETE FROM daily_metrics")
        .execute(a.pool())
        .await
        .unwrap();
}
