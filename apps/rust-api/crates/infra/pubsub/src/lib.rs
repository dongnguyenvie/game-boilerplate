//! `rb_infra_pubsub`: publish messages to topics.
//!
//! Delivery goes to every subscriber of the topic, at most once, with no persistence: a
//! subscriber whose buffer is full misses messages, as with Redis pub/sub. Drivers behind cargo
//! features: `memory` (tokio broadcast, default) and `redis`.

use async_trait::async_trait;

#[cfg(feature = "contract")]
pub mod contract;
#[cfg(feature = "memory")]
pub mod memory;
#[cfg(feature = "redis")]
pub mod redis_driver;

/// Default per-subscriber buffer.
pub const DEFAULT_BUFFER: usize = 64;

/// Pub/sub failure.
#[derive(Debug, thiserror::Error)]
pub enum PubSubError {
    /// A call after `close`.
    #[error("pubsub: closed")]
    Closed,
    /// The backend failed (connection, protocol).
    #[error("pubsub: backend: {0}")]
    Backend(String),
}

pub type Result<T> = std::result::Result<T, PubSubError>;

/// One published payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub topic: String,
    pub payload: Vec<u8>,
}

/// Receives the messages of one topic until dropped or the pub/sub is closed.
///
/// Dropping it (or [`Subscription::close`]) releases everything the driver holds for it at once:
/// no task, buffer or backend subscription outlives it.
pub struct Subscription {
    inner: Inner,
    /// Driver cleanup run on drop, after the receiver is gone.
    guard: Option<Box<dyn Send + Sync>>,
}

enum Inner {
    Mpsc(tokio::sync::mpsc::Receiver<Message>),
    #[cfg(feature = "memory")]
    Broadcast(Option<tokio::sync::broadcast::Receiver<Message>>),
}

impl Subscription {
    /// A subscription fed through `rx`; `guard` is dropped when the subscription ends.
    #[cfg_attr(not(feature = "redis"), allow(dead_code))]
    pub(crate) fn new(
        rx: tokio::sync::mpsc::Receiver<Message>,
        guard: impl Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Inner::Mpsc(rx),
            guard: Some(Box::new(guard)),
        }
    }

    /// A subscription reading a broadcast channel directly (no forwarder task).
    #[cfg(feature = "memory")]
    pub(crate) fn broadcast(
        rx: tokio::sync::broadcast::Receiver<Message>,
        guard: impl Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Inner::Broadcast(Some(rx)),
            guard: Some(Box::new(guard)),
        }
    }

    /// The next message; `None` once the subscription ended. A lagging subscriber skips what it
    /// missed (at most once).
    pub async fn recv(&mut self) -> Option<Message> {
        match &mut self.inner {
            Inner::Mpsc(rx) => rx.recv().await,
            #[cfg(feature = "memory")]
            Inner::Broadcast(rx) => loop {
                let r = rx.as_mut()?;
                match r.recv().await {
                    Ok(m) => return Some(m),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            },
        }
    }

    /// Ends the subscription and releases what the driver holds for it; `recv` then returns what
    /// was already buffered, then `None`.
    pub fn close(&mut self) {
        match &mut self.inner {
            Inner::Mpsc(rx) => rx.close(),
            #[cfg(feature = "memory")]
            Inner::Broadcast(rx) => *rx = None,
        }
        self.guard = None;
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // The receiver goes first, so the guard sees it gone (memory: `receiver_count`).
        match &mut self.inner {
            Inner::Mpsc(rx) => rx.close(),
            #[cfg(feature = "memory")]
            Inner::Broadcast(rx) => *rx = None,
        }
        self.guard = None;
    }
}

/// The publish / subscribe component.
// async_trait on a `Result`-returning trait trips this lint (false positive).
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait PubSub: Send + Sync {
    async fn publish(&self, topic: &str, payload: &[u8]) -> Result<()>;
    async fn subscribe(&self, topic: &str) -> Result<Subscription>;
    /// Ends every subscription; later calls fail with [`PubSubError::Closed`].
    async fn close(&self) -> Result<()>;
}
