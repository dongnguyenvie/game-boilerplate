//! In-process driver on moka (`CACHE_DRIVER=memory`): per-entry expiry, `incr` atomic per key.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use moka::future::Cache as Moka;

use crate::{Cache, CacheError, Result};

#[derive(Clone)]
struct Entry {
    value: Arc<Vec<u8>>,
    expires_at: Option<Instant>,
}

impl Entry {
    fn live(&self, now: Instant) -> bool {
        self.expires_at.is_none_or(|t| now < t)
    }
}

/// Per-entry expiry read from the entry itself.
struct PerEntry;

impl moka::Expiry<String, Entry> for PerEntry {
    fn expire_after_create(&self, _k: &String, v: &Entry, now: Instant) -> Option<Duration> {
        v.expires_at.map(|t| t.saturating_duration_since(now))
    }
    fn expire_after_update(
        &self,
        _k: &String,
        v: &Entry,
        now: Instant,
        _left: Option<Duration>,
    ) -> Option<Duration> {
        v.expires_at.map(|t| t.saturating_duration_since(now))
    }
}

/// Concurrency-safe in-memory [`Cache`].
pub struct MemoryCache {
    inner: Moka<String, Entry>,
    closed: AtomicBool,
}

impl MemoryCache {
    /// A cache holding at most `max_capacity` entries.
    pub fn new(max_capacity: u64) -> Self {
        let inner = Moka::builder()
            .max_capacity(max_capacity)
            .expire_after(PerEntry)
            .build();
        Self {
            inner,
            closed: AtomicBool::new(false),
        }
    }

    fn check(&self) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            Err(CacheError::Closed)
        } else {
            Ok(())
        }
    }

    fn expiry(ttl: Duration) -> Option<Instant> {
        (!ttl.is_zero()).then(|| Instant::now() + ttl)
    }
}

#[async_trait]
impl Cache for MemoryCache {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.check()?;
        Ok(self
            .inner
            .get(key)
            .await
            .filter(|e| e.live(Instant::now()))
            .map(|e| e.value.as_ref().clone()))
    }

    async fn set(&self, key: &str, value: &[u8], ttl: Duration) -> Result<()> {
        self.check()?;
        let entry = Entry {
            value: Arc::new(value.to_vec()),
            expires_at: Self::expiry(ttl),
        };
        self.inner.insert(key.to_owned(), entry).await;
        Ok(())
    }

    async fn delete(&self, keys: &[&str]) -> Result<()> {
        self.check()?;
        for k in keys {
            self.inner.invalidate(*k).await;
        }
        Ok(())
    }

    async fn incr(&self, key: &str, ttl: Duration) -> Result<i64> {
        self.check()?;
        let fail = std::sync::Mutex::new(false);
        let entry = self
            .inner
            .entry(key.to_owned())
            .and_compute_with(|cur| {
                let now = Instant::now();
                let (n, expires_at) = match cur.map(|e| e.into_value()).filter(|e| e.live(now)) {
                    Some(e) => match std::str::from_utf8(&e.value)
                        .ok()
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        Some(n) => (n + 1, e.expires_at),
                        None => {
                            if let Ok(mut f) = fail.lock() {
                                *f = true;
                            }
                            return std::future::ready(moka::ops::compute::Op::Nop);
                        }
                    },
                    None => (1, Self::expiry(ttl)),
                };
                let value = Arc::new(n.to_string().into_bytes());
                std::future::ready(moka::ops::compute::Op::Put(Entry { value, expires_at }))
            })
            .await;
        if fail.lock().map(|f| *f).unwrap_or(false) {
            return Err(CacheError::NotInteger);
        }
        let value = match entry {
            moka::ops::compute::CompResult::Inserted(e)
            | moka::ops::compute::CompResult::ReplacedWith(e) => e.into_value().value,
            _ => return Err(CacheError::Backend("incr: no value".into())),
        };
        std::str::from_utf8(&value)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(CacheError::NotInteger)
    }

    async fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::Release);
        self.inner.invalidate_all();
        Ok(())
    }
}
