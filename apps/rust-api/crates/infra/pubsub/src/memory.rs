//! In-process driver on tokio broadcast (`PUBSUB_DRIVER=memory`): one channel per topic, read
//! directly by each [`Subscription`] (no forwarder task); a lagging subscriber skips the messages
//! it missed (at most once). A topic's channel is dropped with its last subscriber.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use tokio::sync::broadcast;

use crate::{DEFAULT_BUFFER, Message, PubSub, PubSubError, Result, Subscription};

#[derive(Default)]
struct State {
    topics: HashMap<String, broadcast::Sender<Message>>,
    closed: bool,
}

type Shared = Arc<Mutex<State>>;

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    // Plain inserts / removes: a panic while holding the lock leaves the map consistent.
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// In-memory [`PubSub`].
pub struct MemoryPubSub {
    buffer: usize,
    state: Shared,
}

/// Drops the topic's channel once its last subscriber is gone.
struct TopicGuard {
    state: Shared,
    topic: String,
}

impl Drop for TopicGuard {
    fn drop(&mut self) {
        let mut s = lock(&self.state);
        if s.topics
            .get(&self.topic)
            .is_some_and(|tx| tx.receiver_count() == 0)
        {
            s.topics.remove(&self.topic);
        }
    }
}

impl MemoryPubSub {
    /// Subscribers buffer up to `buffer` messages each (0 = [`DEFAULT_BUFFER`]).
    pub fn new(buffer: usize) -> Self {
        let buffer = if buffer == 0 { DEFAULT_BUFFER } else { buffer };
        Self {
            buffer,
            state: Arc::default(),
        }
    }

    /// Topics with at least one subscriber (tests and diagnostics).
    pub fn topic_count(&self) -> usize {
        lock(&self.state).topics.len()
    }

    fn open(&self) -> Result<MutexGuard<'_, State>> {
        let s = lock(&self.state);
        if s.closed {
            Err(PubSubError::Closed)
        } else {
            Ok(s)
        }
    }
}

#[async_trait]
impl PubSub for MemoryPubSub {
    async fn publish(&self, topic: &str, payload: &[u8]) -> Result<()> {
        let s = self.open()?;
        if let Some(tx) = s.topics.get(topic) {
            // No receiver is not an error: nobody listens.
            let _ = tx.send(Message {
                topic: topic.to_owned(),
                payload: payload.to_vec(),
            });
        }
        Ok(())
    }

    async fn subscribe(&self, topic: &str) -> Result<Subscription> {
        let mut s = self.open()?;
        let buffer = self.buffer;
        let rx = s
            .topics
            .entry(topic.to_owned())
            .or_insert_with(|| broadcast::channel(buffer).0)
            .subscribe();
        let guard = TopicGuard {
            state: self.state.clone(),
            topic: topic.to_owned(),
        };
        Ok(Subscription::broadcast(rx, guard))
    }

    async fn close(&self) -> Result<()> {
        let mut s = lock(&self.state);
        s.closed = true;
        // Dropping the senders ends every subscription.
        s.topics.clear();
        Ok(())
    }
}
