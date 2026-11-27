//! Redis driver (`PUBSUB_DRIVER=redis`): `PUBLISH` on the pool, and **one** shared subscribe
//! connection per process that multiplexes every channel. Channels are named `prefix + topic`
//! (config `REDIS_KEY_PREFIX`); a message of another prefix never crosses over. At most once, like
//! the memory driver.
//!
//! A local map fans each channel out to its subscribers: the first subscriber of a channel sends
//! `SUBSCRIBE`, dropping the last one sends `UNSUBSCRIBE`, and the connection is opened on the
//! first channel and closed once no channel has been left for [`IDLE_CLOSE`]. One task applies these changes in order, so
//! a subscribe racing an unsubscribe of the same channel always ends in the state the map wants.
//! When the connection is lost every subscription ends (`recv` returns `None`); the next
//! subscribe opens a new connection.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use deadpool_redis::{Config, Pool, Runtime};
use futures_util::StreamExt;
use redis::AsyncCommands;
use redis::aio::{PubSubSink, PubSubStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::{DEFAULT_BUFFER, Message, PubSub, PubSubError, Result, Subscription};

/// How long the subscribe connection stays open without any channel before it is closed, so a
/// member reconnecting does not reopen it each time.
pub const IDLE_CLOSE: Duration = Duration::from_secs(30);

fn backend(e: impl std::fmt::Display) -> PubSubError {
    PubSubError::Backend(e.to_string())
}

/// The local subscribers of one channel.
struct Topic {
    /// Topic name without the prefix, as handed to subscribers.
    topic: String,
    subs: HashMap<u64, mpsc::Sender<Message>>,
}

#[derive(Default)]
struct State {
    /// Channel (`prefix + topic`) → subscribers; a channel without subscribers is removed.
    topics: HashMap<String, Topic>,
    next_id: u64,
    closed: bool,
}

type Shared = Arc<Mutex<State>>;

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    // Plain inserts / removes: a panic while holding the lock leaves the map consistent.
    state.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Stats {
    opened: AtomicU64,
    connected: AtomicBool,
}

enum Cmd {
    /// Make Redis match the map for this channel; the reply says whether it does.
    Sync(String, Option<oneshot::Sender<Result<()>>>),
    /// The reader of connection `n` ended.
    Lost(u64),
}

/// Aborts the task when dropped.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Removes one subscriber; the last one of a channel asks for `UNSUBSCRIBE`.
struct SubGuard {
    state: Shared,
    cmds: mpsc::UnboundedSender<Cmd>,
    channel: String,
    id: u64,
}

impl Drop for SubGuard {
    fn drop(&mut self) {
        let mut s = lock(&self.state);
        let Some(t) = s.topics.get_mut(&self.channel) else {
            return;
        };
        t.subs.remove(&self.id);
        if t.subs.is_empty() {
            s.topics.remove(&self.channel);
            drop(s);
            let _ = self
                .cmds
                .send(Cmd::Sync(std::mem::take(&mut self.channel), None));
        }
    }
}

/// Redis-backed [`PubSub`].
pub struct RedisPubSub {
    pool: Pool,
    prefix: String,
    buffer: usize,
    state: Shared,
    stats: Arc<Stats>,
    cmds: mpsc::UnboundedSender<Cmd>,
    actor: Mutex<Option<AbortOnDrop>>,
}

impl RedisPubSub {
    /// Connects to `url` and pings it; subscribers buffer up to `buffer` messages (0 = default).
    pub async fn connect(url: &str, prefix: &str, buffer: usize) -> Result<Self> {
        Self::connect_with(url, prefix, buffer, IDLE_CLOSE).await
    }

    /// [`RedisPubSub::connect`] with the idle delay before the unused subscribe connection closes.
    pub async fn connect_with(
        url: &str,
        prefix: &str,
        buffer: usize,
        idle_close: Duration,
    ) -> Result<Self> {
        let client = redis::Client::open(url).map_err(backend)?;
        let pool = Config::from_url(url)
            .create_pool(Some(Runtime::Tokio1))
            .map_err(backend)?;
        let mut conn = pool.get().await.map_err(backend)?;
        redis::cmd("PING")
            .query_async::<()>(&mut conn)
            .await
            .map_err(backend)?;
        let state = Shared::default();
        let stats = Arc::new(Stats::default());
        let (cmds, rx) = mpsc::unbounded_channel();
        let actor = Actor {
            client,
            state: state.clone(),
            stats: stats.clone(),
            cmds: cmds.downgrade(),
            conn: None,
            subscribed: HashSet::new(),
            generation: 0,
            idle_close,
        };
        let actor = AbortOnDrop(tokio::spawn(actor.run(rx)));
        Ok(Self {
            pool,
            prefix: prefix.to_owned(),
            buffer: if buffer == 0 { DEFAULT_BUFFER } else { buffer },
            state,
            stats,
            cmds,
            actor: Mutex::new(Some(actor)),
        })
    }

    /// Subscribe connections opened so far (one at a time at most; tests and diagnostics).
    pub fn subscribe_connections_opened(&self) -> u64 {
        self.stats.opened.load(Ordering::SeqCst)
    }

    /// `true` while the shared subscribe connection is open (it closes when unused).
    pub fn subscribe_connected(&self) -> bool {
        self.stats.connected.load(Ordering::SeqCst)
    }

    fn check(&self) -> Result<()> {
        if lock(&self.state).closed {
            Err(PubSubError::Closed)
        } else {
            Ok(())
        }
    }

    fn shut(&self) {
        {
            let mut s = lock(&self.state);
            s.closed = true;
            // Dropping the senders ends every subscription.
            s.topics.clear();
        }
        // Aborting the actor drops the subscribe connection and its reader.
        self.actor.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.stats.connected.store(false, Ordering::SeqCst);
    }
}

impl Drop for RedisPubSub {
    fn drop(&mut self) {
        self.shut();
    }
}

#[async_trait]
impl PubSub for RedisPubSub {
    async fn publish(&self, topic: &str, payload: &[u8]) -> Result<()> {
        self.check()?;
        let mut c = self.pool.get().await.map_err(backend)?;
        c.publish::<_, _, ()>(format!("{}{topic}", self.prefix), payload)
            .await
            .map_err(backend)
    }

    async fn subscribe(&self, topic: &str) -> Result<Subscription> {
        let channel = format!("{}{topic}", self.prefix);
        let (tx, rx) = mpsc::channel(self.buffer);
        let id = {
            let mut s = lock(&self.state);
            if s.closed {
                return Err(PubSubError::Closed);
            }
            let id = s.next_id;
            s.next_id += 1;
            s.topics
                .entry(channel.clone())
                .or_insert_with(|| Topic {
                    topic: topic.to_owned(),
                    subs: HashMap::new(),
                })
                .subs
                .insert(id, tx);
            id
        };
        // From here on, an early return or a cancelled call drops the guard and cleans up.
        let sub = Subscription::new(
            rx,
            SubGuard {
                state: self.state.clone(),
                cmds: self.cmds.clone(),
                channel: channel.clone(),
                id,
            },
        );
        let (reply, done) = oneshot::channel();
        self.cmds
            .send(Cmd::Sync(channel, Some(reply)))
            .map_err(|_| PubSubError::Closed)?;
        done.await.map_err(|_| PubSubError::Closed)??;
        Ok(sub)
    }

    async fn close(&self) -> Result<()> {
        self.shut();
        self.pool.close();
        Ok(())
    }
}

/// The open subscribe connection.
struct Conn {
    sink: PubSubSink,
    generation: u64,
    _reader: AbortOnDrop,
}

/// Owns the subscribe connection and applies channel changes one at a time.
struct Actor {
    client: redis::Client,
    state: Shared,
    stats: Arc<Stats>,
    cmds: mpsc::WeakUnboundedSender<Cmd>,
    conn: Option<Conn>,
    /// Channels Redis has us subscribed to.
    subscribed: HashSet<String>,
    generation: u64,
    idle_close: Duration,
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        loop {
            let cmd = if self.conn.is_some() && self.idle() {
                tokio::select! {
                    cmd = rx.recv() => cmd,
                    _ = tokio::time::sleep(self.idle_close) => {
                        // Closed when unused.
                        self.drop_conn();
                        continue;
                    }
                }
            } else {
                rx.recv().await
            };
            let Some(cmd) = cmd else { break };
            match cmd {
                Cmd::Sync(channel, reply) => {
                    let res = self.sync(channel).await;
                    if let Some(reply) = reply {
                        let _ = reply.send(res);
                    }
                }
                Cmd::Lost(generation) => {
                    if self
                        .conn
                        .as_ref()
                        .is_some_and(|c| c.generation == generation)
                    {
                        self.lose("connection lost");
                    }
                }
            }
        }
        self.drop_conn();
    }

    async fn sync(&mut self, channel: String) -> Result<()> {
        let wanted = lock(&self.state).topics.contains_key(&channel);
        let res = match (wanted, self.subscribed.contains(&channel)) {
            (true, false) => match self.sink().await {
                Ok(sink) => match sink.subscribe(&channel).await {
                    Ok(()) => {
                        self.subscribed.insert(channel);
                        Ok(())
                    }
                    Err(e) => {
                        self.lose("subscribe failed");
                        Err(backend(e))
                    }
                },
                Err(e) => Err(e),
            },
            (false, true) => {
                self.subscribed.remove(&channel);
                if let Some(c) = self.conn.as_mut()
                    && c.sink.unsubscribe(&channel).await.is_err()
                {
                    self.lose("unsubscribe failed");
                }
                Ok(())
            }
            _ => Ok(()),
        };
        if self.idle_close.is_zero() && self.idle() {
            self.drop_conn();
        }
        res
    }

    /// No channel is subscribed or wanted.
    fn idle(&self) -> bool {
        self.subscribed.is_empty() && lock(&self.state).topics.is_empty()
    }

    /// The sink of the subscribe connection, opened if needed.
    async fn sink(&mut self) -> Result<&mut PubSubSink> {
        if self.conn.is_none() {
            let ps = self.client.get_async_pubsub().await.map_err(backend)?;
            let (sink, stream) = ps.split();
            self.generation += 1;
            let reader = tokio::spawn(read(
                stream,
                self.state.clone(),
                self.cmds.clone(),
                self.generation,
            ));
            self.stats.opened.fetch_add(1, Ordering::SeqCst);
            self.stats.connected.store(true, Ordering::SeqCst);
            self.conn = Some(Conn {
                sink,
                generation: self.generation,
                _reader: AbortOnDrop(reader),
            });
        }
        match self.conn.as_mut() {
            Some(c) => Ok(&mut c.sink),
            None => Err(backend("no subscribe connection")),
        }
    }

    /// The connection is broken: drop it and end every subscription (`recv` returns `None`), so
    /// subscribers learn it and subscribe again on a new connection.
    fn lose(&mut self, why: &str) {
        tracing::warn!(reason = why, "pubsub: redis subscribe connection dropped");
        self.drop_conn();
        lock(&self.state).topics.clear();
    }

    fn drop_conn(&mut self) {
        self.conn = None;
        self.subscribed.clear();
        self.stats.connected.store(false, Ordering::SeqCst);
    }
}

/// Fans every message of the subscribe connection out to the channel's local subscribers.
async fn read(
    mut stream: PubSubStream,
    state: Shared,
    cmds: mpsc::WeakUnboundedSender<Cmd>,
    generation: u64,
) {
    while let Some(m) = stream.next().await {
        let s = lock(&state);
        if let Some(t) = s.topics.get(m.get_channel_name()) {
            for tx in t.subs.values() {
                // A full buffer drops the message (at most once).
                let _ = tx.try_send(Message {
                    topic: t.topic.clone(),
                    payload: m.get_payload_bytes().to_vec(),
                });
            }
        }
    }
    if let Some(cmds) = cmds.upgrade() {
        let _ = cmds.send(Cmd::Lost(generation));
    }
}
