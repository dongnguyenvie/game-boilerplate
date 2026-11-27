//! `rb_infra_ratelimit`: a fixed-window limiter on `Cache::incr`, so it works on every cache driver
//! and is shared across processes once the cache is. governor is not used: the window on the cache
//! gives the same answer on memory and redis.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use rb_infra_cache::{Cache, CacheError};

#[cfg(feature = "contract")]
pub mod contract;

/// A limit of `limit` hits per `window`.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub limit: u32,
    pub window: Duration,
}

/// The outcome of one hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub allowed: bool,
    pub remaining: u32,
    /// Time left in the window when refused.
    pub retry_after: Duration,
}

/// Counts hits per key.
// async_trait on a `Result`-returning trait trips this lint (false positive).
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Limiter: Send + Sync {
    async fn allow(&self, key: &str, rule: Rule) -> Result<Outcome, CacheError>;
    /// Releases the limiter (and so its cache).
    async fn close(&self) -> Result<(), CacheError>;
}

/// Counts hits in windows aligned to the epoch.
pub struct FixedWindow {
    cache: Arc<dyn Cache>,
    prefix: String,
}

impl FixedWindow {
    /// A limiter whose cache keys start with `prefix`.
    pub fn new(cache: Arc<dyn Cache>, prefix: impl Into<String>) -> Self {
        Self {
            cache,
            prefix: prefix.into(),
        }
    }
}

#[async_trait]
impl Limiter for FixedWindow {
    async fn allow(&self, key: &str, rule: Rule) -> Result<Outcome, CacheError> {
        if rule.limit == 0 || rule.window.is_zero() {
            return Ok(Outcome {
                allowed: true,
                remaining: 0,
                retry_after: Duration::ZERO,
            });
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let w = rule.window.as_nanos().max(1);
        let into = now.as_nanos() % w;
        let start_secs = (now.as_nanos() - into) / 1_000_000_000;
        let left = Duration::from_nanos(u64::try_from(w - into).unwrap_or(u64::MAX));
        let n = self
            .cache
            .incr(&format!("{}{key}:{start_secs}", self.prefix), left)
            .await?;
        let used = u32::try_from(n).unwrap_or(u32::MAX);
        if used > rule.limit {
            return Ok(Outcome {
                allowed: false,
                remaining: 0,
                retry_after: left,
            });
        }
        Ok(Outcome {
            allowed: true,
            remaining: rule.limit - used,
            retry_after: Duration::ZERO,
        })
    }

    async fn close(&self) -> Result<(), CacheError> {
        self.cache.close().await
    }
}
