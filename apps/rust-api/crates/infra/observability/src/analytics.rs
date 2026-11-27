//! Product analytics: [`NoopAnalytics`] without a key, [`PostHog`] otherwise.
//!
//! PostHog is a small client over `reqwest` (the capture API, `POST <host>/batch/`): events queue
//! on a bounded channel, one task sends them in batches every second or at 20 events, and
//! [`Analytics::close`] flushes the rest. `capture` never blocks and never fails the request: a full
//! queue drops the event with a warning.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};

/// Properties of an event.
pub type Props = Map<String, Value>;

type CloseFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Records product events.
pub trait Analytics: Send + Sync {
    fn capture(&self, distinct_id: &str, event: &str, props: Props);
    /// Sends what is queued; call at shutdown.
    fn close(&self) -> CloseFuture<'_>;
}

/// Drops every event (no `POSTHOG_KEY`).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopAnalytics;

impl Analytics for NoopAnalytics {
    fn capture(&self, _distinct_id: &str, _event: &str, _props: Props) {}

    fn close(&self) -> CloseFuture<'_> {
        Box::pin(async {})
    }
}

/// `POSTHOG_KEY` and `POSTHOG_HOST`.
#[derive(Debug, Clone)]
pub struct PostHogOptions {
    pub key: String,
    pub host: String,
}

enum Msg {
    Event(Value),
    Flush(oneshot::Sender<()>),
}

const QUEUE: usize = 1024;
const BATCH: usize = 20;
const INTERVAL: Duration = Duration::from_secs(1);

/// The PostHog client. Must be built inside a Tokio runtime.
#[derive(Debug)]
pub struct PostHog {
    tx: mpsc::Sender<Msg>,
}

impl PostHog {
    /// Starts the sender task.
    pub fn new(o: PostHogOptions) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let url = format!("{}/batch/", o.host.trim_end_matches('/'));
        let (tx, rx) = mpsc::channel(QUEUE);
        tokio::spawn(run(rx, client, url, o.key));
        Ok(Self { tx })
    }
}

impl Analytics for PostHog {
    fn capture(&self, distinct_id: &str, event: &str, props: Props) {
        let e = json!({
            "event": event,
            "distinct_id": distinct_id,
            "properties": props,
            "timestamp": chrono::Utc::now().to_rfc3339(),
        });
        if self.tx.try_send(Msg::Event(e)).is_err() {
            tracing::warn!(event, "posthog: queue full or closed, event dropped");
        }
    }

    fn close(&self) -> CloseFuture<'_> {
        Box::pin(async move {
            let (done, wait) = oneshot::channel();
            if self.tx.send(Msg::Flush(done)).await.is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(5), wait).await;
            }
        })
    }
}

async fn run(mut rx: mpsc::Receiver<Msg>, client: reqwest::Client, url: String, key: String) {
    let mut batch: Vec<Value> = Vec::new();
    let mut tick = tokio::time::interval(INTERVAL);
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(Msg::Event(e)) => {
                    batch.push(e);
                    if batch.len() >= BATCH {
                        send(&client, &url, &key, &mut batch).await;
                    }
                }
                Some(Msg::Flush(done)) => {
                    send(&client, &url, &key, &mut batch).await;
                    let _ = done.send(());
                }
                None => {
                    send(&client, &url, &key, &mut batch).await;
                    return;
                }
            },
            _ = tick.tick() => send(&client, &url, &key, &mut batch).await,
        }
    }
}

async fn send(client: &reqwest::Client, url: &str, key: &str, batch: &mut Vec<Value>) {
    if batch.is_empty() {
        return;
    }
    let events = std::mem::take(batch);
    let n = events.len();
    let body = json!({ "api_key": key, "batch": events });
    match client.post(url).json(&body).send().await {
        Ok(r) if r.status().is_success() => {}
        Ok(r) => tracing::warn!(status = %r.status(), events = n, "posthog: batch refused"),
        Err(e) => tracing::warn!(error = %e, events = n, "posthog: batch failed"),
    }
}
