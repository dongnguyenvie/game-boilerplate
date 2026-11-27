//! [`PostgresOutbox`]: the `outbox_events` table (migration
//! `20261031132448_events_outbox.sql`), written on the caller's transaction and relayed
//! with `FOR UPDATE SKIP LOCKED`, so any number of worker processes relay each event once.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::Notify;
use uuid::Uuid;

use rb_infra_queue::{BoxFuture, Queue};
use rb_kernel_db::{Db, DbError, Tx};

use crate::{BATCH_SIZE, Event, EventsError, Outbox, Publisher, Router, Routes, check_topic};

/// The Postgres [`Outbox`].
pub struct PostgresOutbox {
    db: Db,
    queue: Arc<dyn Queue>,
    routes: Routes,
    wake: Arc<Notify>,
}

impl std::fmt::Debug for PostgresOutbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresOutbox")
            .field("routes", &self.routes)
            .finish_non_exhaustive()
    }
}

impl PostgresOutbox {
    /// The outbox on `db`; its relay enqueues into `queue`.
    pub fn new(db: Db, queue: Arc<dyn Queue>) -> Self {
        Self {
            db,
            queue,
            routes: Routes::new(),
            wake: Arc::new(Notify::new()),
        }
    }

    /// The routes [`crate::listen`] fills.
    pub fn routes(&self) -> &Routes {
        &self.routes
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    topic: String,
    payload: serde_json::Value,
    created_at: DateTime<Utc>,
}

impl Publisher for PostgresOutbox {
    fn publish<'a, 'c>(
        &'a self,
        tx: &'a mut Tx<'c>,
        topic: &'a str,
        payload: serde_json::Value,
    ) -> BoxFuture<'a, Result<(), EventsError>> {
        Box::pin(async move {
            check_topic(topic)?;
            sqlx::query(
                "INSERT INTO outbox_events (id, topic, payload, created_at) VALUES ($1, $2, $3, $4)",
            )
            .bind(rb_kernel_core::ids::new())
            .bind(topic)
            .bind(payload)
            .bind(Utc::now())
            .execute(tx.executor())
            .await
            .map_err(DbError::from_sqlx)?;
            // Wake this process's relay once the event is visible (after commit).
            let wake = Arc::clone(&self.wake);
            tx.after_commit(async move { wake.notify_one() });
            Ok(())
        })
    }
}

impl Router for PostgresOutbox {
    fn route(&self, lane: &str, topic: &str) {
        self.routes.route(lane, topic);
    }
}

impl Outbox for PostgresOutbox {
    fn relay_once(&self) -> BoxFuture<'_, Result<usize, EventsError>> {
        Box::pin(async move {
            // Dropping `tx` on an early return rolls the claim back.
            let mut tx = self.db.begin().await?;
            let rows: Vec<Row> = sqlx::query_as(
                "SELECT id, topic, payload, created_at FROM outbox_events \
                 WHERE relayed_at IS NULL ORDER BY created_at, id LIMIT $1 FOR UPDATE SKIP LOCKED",
            )
            .bind(BATCH_SIZE as i64)
            .fetch_all(tx.executor())
            .await
            .map_err(DbError::from_sqlx)?;

            let mut done: Vec<Uuid> = Vec::with_capacity(rows.len());
            for row in rows {
                let event = Event {
                    id: row.id.to_string(),
                    topic: row.topic,
                    payload: row.payload,
                    created_at: row.created_at,
                };
                match self.routes.enqueue(Some(&*self.queue), &event).await {
                    Ok(()) => done.push(row.id),
                    // Shutting down: the batch rolls back and waits for the next start.
                    Err(e) if e.is_closed() => return Err(e),
                    Err(e) => {
                        tracing::error!(
                            component = "events",
                            event = %event.id,
                            topic = %event.topic,
                            error = %e,
                            "events: relay of one event failed"
                        );
                        sqlx::query(
                            "UPDATE outbox_events SET attempts = attempts + 1, last_error = $1 \
                             WHERE id = $2",
                        )
                        .bind(e.to_string())
                        .bind(row.id)
                        .execute(tx.executor())
                        .await
                        .map_err(DbError::from_sqlx)?;
                    }
                }
            }
            if !done.is_empty() {
                sqlx::query("UPDATE outbox_events SET relayed_at = $1 WHERE id = ANY($2)")
                    .bind(Utc::now())
                    .bind(&done)
                    .execute(tx.executor())
                    .await
                    .map_err(DbError::from_sqlx)?;
            }
            tx.commit().await?;
            Ok(done.len())
        })
    }

    fn sweep(&self, before: DateTime<Utc>, limit: i64) -> BoxFuture<'_, Result<u64, EventsError>> {
        Box::pin(async move {
            let res = sqlx::query(
                "DELETE FROM outbox_events WHERE id IN (\
                 SELECT id FROM outbox_events WHERE relayed_at IS NOT NULL AND relayed_at < $1 \
                 ORDER BY relayed_at LIMIT $2)",
            )
            .bind(before)
            .bind(limit)
            .execute(self.db.pool())
            .await
            .map_err(DbError::from_sqlx)?;
            Ok(res.rows_affected())
        })
    }

    fn woken(&self) -> &Notify {
        &self.wake
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    //! Integration tests on Postgres (the `outbox_events` table, created by the migrations): they
    //! run when `DATABASE_URL` is set and skip otherwise. They share one table, so they take a lock
    //! and start from an empty table.

    use std::time::Duration;

    use rb_kernel_db::{DbOptions, in_tx};

    use super::*;
    use crate::testutil::{Mode, RecQueue};
    use crate::{PublisherExt, Relay, listen};

    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct Rig {
        db: Db,
        _guard: tokio::sync::MutexGuard<'static, ()>,
    }

    async fn rig() -> Option<Rig> {
        let Some(url) = std::env::var("DATABASE_URL").ok().filter(|u| !u.is_empty()) else {
            eprintln!("skipped: DATABASE_URL is not set");
            return None;
        };
        let guard = LOCK.lock().await;
        let mut opts = DbOptions::new(url);
        opts.max_connections = 6;
        opts.min_connections = 0;
        let db = Db::connect_lazy(&opts).unwrap();
        sqlx::query("DELETE FROM outbox_events")
            .execute(db.pool())
            .await
            .expect("outbox_events exists: run `rb_bin_cli migrate`");
        Some(Rig { db, _guard: guard })
    }

    fn outbox(rig: &Rig, q: &Arc<RecQueue>) -> Arc<PostgresOutbox> {
        let out = Arc::new(PostgresOutbox::new(
            rig.db.clone(),
            q.clone() as Arc<dyn Queue>,
        ));
        out.route("safety", "a.b");
        out
    }

    async fn count(db: &Db, filter: &str) -> i64 {
        sqlx::query_scalar(&format!(
            "SELECT count(*) FROM outbox_events WHERE {filter}"
        ))
        .fetch_one(db.pool())
        .await
        .unwrap()
    }

    async fn publish_one(db: &Db, out: &Arc<PostgresOutbox>, topic: &str, n: i32) {
        let (out, topic) = (Arc::clone(out), topic.to_owned());
        in_tx(db, |tx| {
            Box::pin(async move { out.publish(tx, &topic, serde_json::json!({ "n": n })).await })
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn publish_joins_transaction() {
        let Some(rig) = rig().await else { return };
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = outbox(&rig, &q);

        // committed with the transaction
        publish_one(&rig.db, &out, "a.b", 1).await;
        assert_eq!(count(&rig.db, "true").await, 1);
        let (topic, payload, relayed, attempts): (
            String,
            serde_json::Value,
            Option<DateTime<Utc>>,
            i32,
        ) = sqlx::query_as("SELECT topic, payload, relayed_at, attempts FROM outbox_events")
            .fetch_one(rig.db.pool())
            .await
            .unwrap();
        assert_eq!(
            (topic.as_str(), payload, relayed, attempts),
            ("a.b", serde_json::json!({ "n": 1 }), None, 0)
        );

        // rolled back with it
        let err: Result<(), EventsError> = in_tx(&rig.db, |tx| {
            let out = out.clone();
            Box::pin(async move {
                out.publish(tx, "a.b", serde_json::json!({ "n": 2 }))
                    .await?;
                Err(EventsError::NoQueue)
            })
        })
        .await;
        assert!(err.is_err());
        let mut tx = rig.db.begin().await.unwrap();
        out.publish(&mut tx, "a.b", serde_json::json!(3))
            .await
            .unwrap();
        drop(tx); // dropped: rolls back
        assert_eq!(count(&rig.db, "true").await, 1, "a rollback leaves no row");

        // an empty topic and an unserializable payload are refused, nothing stored
        let mut tx = rig.db.begin().await.unwrap();
        assert!(matches!(
            out.publish(&mut tx, "", serde_json::json!(1)).await,
            Err(EventsError::EmptyTopic)
        ));
        let mut bad = std::collections::HashMap::new();
        bad.insert(vec![1u8], 1u8);
        assert!(matches!(
            out.publish_json(&mut tx, "a.b", &bad).await,
            Err(EventsError::Payload { .. })
        ));
        tx.rollback().await.unwrap();
        assert_eq!(count(&rig.db, "true").await, 1);

        // a failed insert fails the publish (a closed pool stands in for an unreachable table)
        let mut tx = rig.db.begin().await.unwrap();
        sqlx::query("SAVEPOINT s")
            .execute(tx.executor())
            .await
            .unwrap();
        let q2 = Arc::new(RecQueue::new(Mode::Ok));
        let out2 = PostgresOutbox::new(rig.db.clone(), q2 as Arc<dyn Queue>);
        // a payload Postgres cannot store as jsonb: a NUL in a string
        let res = out2
            .publish(&mut tx, "a.b", serde_json::json!("a\u{0}b"))
            .await;
        assert!(matches!(res, Err(EventsError::Db(_))), "{res:?}");
    }

    #[tokio::test]
    async fn commit_wakes_relay() {
        let Some(rig) = rig().await else { return };
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = outbox(&rig, &q);
        let woke = |out: Arc<PostgresOutbox>| async move {
            tokio::time::timeout(Duration::from_millis(300), out.woken().notified())
                .await
                .is_ok()
        };

        let mut tx = rig.db.begin().await.unwrap();
        out.publish(&mut tx, "a.b", serde_json::json!(1))
            .await
            .unwrap();
        assert!(!woke(out.clone()).await, "not before the commit");
        tx.commit().await.unwrap();
        assert!(woke(out.clone()).await, "the commit wakes the relay");

        let mut tx = rig.db.begin().await.unwrap();
        out.publish(&mut tx, "a.b", serde_json::json!(2))
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert!(!woke(out.clone()).await, "a rollback wakes nobody");
    }

    #[tokio::test]
    async fn relay_once_enqueues_and_marks() {
        let Some(rig) = rig().await else { return };
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = outbox(&rig, &q);
        out.route("push", "a.b");
        publish_one(&rig.db, &out, "a.b", 1).await;
        publish_one(&rig.db, &out, "a.unheard", 2).await;

        assert_eq!(out.relay_once().await.unwrap(), 2);
        let mut names = q.names();
        names.sort();
        assert_eq!(
            names,
            ["push.on-a-b", "safety.on-a-b"],
            "one job per listening lane"
        );
        assert_eq!(
            count(&rig.db, "relayed_at IS NOT NULL").await,
            2,
            "an unheard event is marked too"
        );
        assert!(q.ids().iter().all(|i| i.contains(":on:")));
        // the job payload is the stored event
        let body = q.jobs.lock().unwrap()[0].1.clone();
        assert_eq!(body["topic"], "a.b");
        assert_eq!(body["payload"], serde_json::json!({ "n": 1 }));
        assert!(uuid::Uuid::parse_str(body["id"].as_str().unwrap()).is_ok());

        assert_eq!(
            out.relay_once().await.unwrap(),
            0,
            "relayed rows are not claimed again"
        );
        assert_eq!(q.names().len(), 2);
    }

    #[tokio::test]
    async fn relay_once_records_failure() {
        let Some(rig) = rig().await else { return };
        let q = Arc::new(RecQueue::new(Mode::FailOn("safety")));
        let out = outbox(&rig, &q);
        publish_one(&rig.db, &out, "a.b", 1).await;

        assert_eq!(out.relay_once().await.unwrap(), 0);
        let (relayed, attempts, err): (Option<DateTime<Utc>>, i32, Option<String>) =
            sqlx::query_as("SELECT relayed_at, attempts, last_error FROM outbox_events")
                .fetch_one(rig.db.pool())
                .await
                .unwrap();
        assert!(relayed.is_none(), "the row stays");
        assert_eq!(attempts, 1);
        assert!(err.unwrap().contains("safety.on-a-b"));
        assert_eq!(out.relay_once().await.unwrap(), 0);
        assert_eq!(count(&rig.db, "attempts = 2").await, 1);

        // a closed queue rolls the batch back: no attempt is recorded
        q.set(Mode::Closed);
        assert!(out.relay_once().await.unwrap_err().is_closed());
        assert_eq!(
            count(&rig.db, "attempts = 2 AND relayed_at IS NULL").await,
            1
        );

        // the queue recovers: the event is relayed, the last error is kept for the record
        q.set(Mode::Ok);
        assert_eq!(out.relay_once().await.unwrap(), 1);
        assert_eq!(
            count(&rig.db, "relayed_at IS NOT NULL AND attempts = 2").await,
            1
        );
    }

    #[tokio::test]
    async fn relay_once_skip_locked() {
        let Some(rig) = rig().await else { return };
        let total = BATCH_SIZE + 50;
        sqlx::query(
            "INSERT INTO outbox_events (id, topic, payload, created_at) \
             SELECT gen_random_uuid(), 'a.b', '{}'::jsonb, now() + (g || ' milliseconds')::interval \
             FROM generate_series(1, $1) g",
        )
        .bind(total as i32)
        .execute(rig.db.pool())
        .await
        .unwrap();

        // The first relay claims a full batch and holds it open (slow enqueues); the second starts
        // meanwhile and must skip the locked rows and take the rest.
        let qa = Arc::new(RecQueue::new(Mode::Ok).slow(Duration::from_millis(10)));
        let qb = Arc::new(RecQueue::new(Mode::Ok));
        let (a, b) = (outbox(&rig, &qa), outbox(&rig, &qb));
        let ta = tokio::spawn({
            let a = a.clone();
            async move { a.relay_once().await.unwrap() }
        });
        tokio::time::sleep(Duration::from_millis(250)).await;
        let nb = b.relay_once().await.unwrap();
        let na = ta.await.unwrap();
        assert_eq!(na, BATCH_SIZE);
        assert_eq!(
            nb,
            total - BATCH_SIZE,
            "the second relay took the rows the first had not locked"
        );
        let mut ids = qa.ids();
        ids.extend(qb.ids());
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n, "no event was relayed twice");
        assert_eq!(n, total);
        assert_eq!(count(&rig.db, "relayed_at IS NULL").await, 0);
    }

    #[tokio::test]
    async fn sweep_deletes_old_relayed() {
        let Some(rig) = rig().await else { return };
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = outbox(&rig, &q);
        sqlx::query(
            "INSERT INTO outbox_events (id, topic, payload, relayed_at) VALUES \
             (gen_random_uuid(), 'a.b', '{}', now() - interval '10 days'), \
             (gen_random_uuid(), 'a.b', '{}', now() - interval '9 days'), \
             (gen_random_uuid(), 'a.b', '{}', now() - interval '8 days'), \
             (gen_random_uuid(), 'a.b', '{}', now() - interval '1 day'), \
             (gen_random_uuid(), 'a.b', '{}', NULL)",
        )
        .execute(rig.db.pool())
        .await
        .unwrap();
        let before = Utc::now() - chrono::Duration::days(7);
        assert_eq!(
            out.sweep(before, 2).await.unwrap(),
            2,
            "bounded by the limit, oldest first"
        );
        assert_eq!(
            count(&rig.db, "relayed_at < now() - interval '9 days 12 hours'").await,
            0
        );
        assert_eq!(out.sweep(before, 10).await.unwrap(), 1);
        assert_eq!(out.sweep(before, 10).await.unwrap(), 0);
        assert_eq!(
            count(&rig.db, "true").await,
            2,
            "recent and unrelayed rows stay"
        );
    }

    #[tokio::test]
    async fn relay_drains_on_tick_without_a_wake() {
        let Some(rig) = rig().await else { return };
        let q = Arc::new(RecQueue::new(Mode::Ok));
        let out = outbox(&rig, &q);
        let relay = Relay::new(out.clone() as Arc<dyn Outbox>, Duration::from_millis(200)).start();
        // another process publishes: this one's relay is not woken, only its interval finds it
        sqlx::query("INSERT INTO outbox_events (id, topic, payload) VALUES (gen_random_uuid(), 'a.b', '{}')")
            .execute(rig.db.pool())
            .await
            .unwrap();
        for _ in 0..100 {
            if !q.names().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        relay.shutdown(Duration::from_secs(2)).await;
        assert_eq!(q.names(), ["safety.on-a-b"]);
    }

    #[tokio::test]
    async fn publish_relay_listen_end_to_end() {
        let Some(rig) = rig().await else { return };
        use std::sync::Mutex;
        let queue = rb_infra_queue::QueueService::memory();
        let out = Arc::new(PostgresOutbox::new(
            rig.db.clone(),
            Arc::new(queue.clone()) as Arc<dyn Queue>,
        ));
        let got = Arc::new(Mutex::new(Vec::new()));
        let mut reg = rb_infra_queue::JobRegistry::new();
        let g = Arc::clone(&got);
        listen(
            &mut reg,
            &*out,
            "safety",
            "chats.messageSent",
            move |p: serde_json::Value, d| {
                let g = Arc::clone(&g);
                async move {
                    g.lock()
                        .unwrap()
                        .push((p["id"].as_str().unwrap().to_owned(), d.event_id));
                    Ok(())
                }
            },
        )
        .unwrap();
        let workers = queue
            .start(reg, rb_infra_queue::WorkerConfig::default())
            .unwrap();
        let relay = Relay::new(out.clone() as Arc<dyn Outbox>, Duration::from_secs(30)).start();

        for id in ["m1", "m2"] {
            in_tx(&rig.db, |tx| {
                let out = out.clone();
                Box::pin(async move {
                    out.publish_json(tx, "chats.messageSent", &serde_json::json!({ "id": id }))
                        .await
                })
            })
            .await
            .unwrap();
        }
        for _ in 0..200 {
            if got.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        workers.shutdown().await;
        relay.shutdown(Duration::from_secs(2)).await;
        let mut got = got.lock().unwrap().clone();
        got.sort();
        assert_eq!(
            got.len(),
            2,
            "each event reached the listener once: {got:?}"
        );
        assert_eq!(got[0].0, "m1");
        assert_eq!(got[1].0, "m2");
        assert_eq!(count(&rig.db, "relayed_at IS NOT NULL").await, 2);
    }
}
