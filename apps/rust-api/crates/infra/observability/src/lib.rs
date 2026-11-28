//! `rb_infra_observability`: logs, error tracking and product analytics.
//!
//! - [`logging`]: `tracing-subscriber`, JSON in production and pretty elsewhere, level from
//!   `LOG_LEVEL` (`RUST_LOG` directives win when set).
//! - [`sentry_setup`]: Sentry, off without a DSN, with the `sentry-tower` layers for HTTP.
//! - [`log_ring`]: the last N events in memory, for the agent debug routes.
//! - [`analytics`]: the [`Analytics`] trait, a no-op driver and PostHog over `reqwest`.
//!
//! Not ported: OpenTelemetry/OTLP export (`OTEL_EXPORTER_OTLP_ENDPOINT`). No OTel crate is pinned
//! in the workspace; spans exist through `tracing` and reach Sentry only.

pub mod analytics;
pub mod log_ring;
pub mod logging;
pub mod sentry_setup;

pub use analytics::{Analytics, NoopAnalytics, PostHog, PostHogOptions};
pub use log_ring::{LogRecord, LogRing};
pub use logging::{LogFormat, LogOptions, init_logging};
pub use sentry_setup::{
    NewSentryLayer, SentryGuard, SentryHttpLayer, SentryOptions, capture_error, init_sentry,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use axum::extract::State;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{Value, json};

    use super::*;

    type Posts = Arc<Mutex<Vec<Value>>>;

    async fn mock() -> (String, Posts) {
        let posts: Posts = Arc::default();
        async fn batch(State(p): State<Posts>, Json(b): Json<Value>) -> Json<Value> {
            p.lock().unwrap().push(b);
            Json(json!({"status": 1}))
        }
        let app = Router::new()
            .route("/batch/", post(batch))
            .with_state(posts.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (base, posts)
    }

    fn props(k: &str, v: i64) -> analytics::Props {
        json!({ k: v }).as_object().unwrap().clone()
    }

    fn events(p: &Posts) -> Vec<Value> {
        p.lock()
            .unwrap()
            .iter()
            .flat_map(|b| b["batch"].as_array().unwrap().clone())
            .collect()
    }

    #[tokio::test]
    async fn posthog_batches_and_flushes() {
        let (base, posts) = mock().await;
        // a trailing slash on the host is tolerated
        let ph = PostHog::new(PostHogOptions {
            key: "phc_test".into(),
            host: format!("{base}/"),
        })
        .unwrap();
        for i in 0..25 {
            ph.capture("user-1", "photo_uploaded", props("n", i));
        }
        // the 20-event batch goes out without waiting for the 1 s tick
        for _ in 0..50 {
            if !posts.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            posts.lock().unwrap()[0]["batch"].as_array().unwrap().len(),
            20
        );
        // close flushes the remaining five
        ph.close().await;
        let all = events(&posts);
        assert_eq!(all.len(), 25);
        assert_eq!(posts.lock().unwrap()[0]["api_key"], "phc_test");
        assert_eq!(all[0]["event"], "photo_uploaded");
        assert_eq!(all[0]["distinct_id"], "user-1");
        assert_eq!(all[0]["properties"]["n"], 0);
        assert!(all[0]["timestamp"].as_str().unwrap().contains('T'));
        // closing with nothing queued posts nothing more
        let before = posts.lock().unwrap().len();
        ph.close().await;
        assert_eq!(posts.lock().unwrap().len(), before);
    }

    #[tokio::test]
    async fn posthog_capture_does_not_block() {
        let (base, posts) = mock().await;
        let ph = PostHog::new(PostHogOptions {
            key: "k".into(),
            host: base,
        })
        .unwrap();
        // current-thread runtime: the sender task cannot run during this loop, so the queue (1024)
        // fills and the rest is dropped; the loop must still finish at once.
        let t = Instant::now();
        for i in 0..5000 {
            ph.capture("u", "e", props("i", i));
        }
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        ph.close().await;
        assert_eq!(events(&posts).len(), 1024);
        // noop driver
        NoopAnalytics.capture("u", "e", analytics::Props::new());
        NoopAnalytics.close().await;
    }

    #[tokio::test]
    async fn posthog_survives_a_dead_host() {
        let ph = PostHog::new(PostHogOptions {
            key: "k".into(),
            host: "http://127.0.0.1:1".into(),
        })
        .unwrap();
        ph.capture("u", "e", analytics::Props::new());
        ph.close().await; // returns, no panic
    }
}
