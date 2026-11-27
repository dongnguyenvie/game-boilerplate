//! `rb_infra_cache`: a key-value cache with expiry.
//!
//! Values are copied in and out, a zero ttl means no expiry. Drivers sit behind cargo features:
//! `memory` (moka, default) and `redis` (deadpool-redis, one Lua script for `incr`).

use std::time::Duration;

use async_trait::async_trait;

#[cfg(feature = "contract")]
pub mod contract;
#[cfg(feature = "memory")]
pub mod memory;
#[cfg(feature = "redis")]
pub mod redis_driver;

/// Cache failure.
#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    /// `incr` on a key whose value is not an integer.
    #[error("cache: value is not an integer")]
    NotInteger,
    /// A call after `close`.
    #[error("cache: closed")]
    Closed,
    /// The backend failed (connection, protocol).
    #[error("cache: backend: {0}")]
    Backend(String),
}

pub type Result<T> = std::result::Result<T, CacheError>;

/// Stores bytes by key.
// async_trait on a `Result`-returning trait trips this lint (false positive).
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Cache: Send + Sync {
    /// The value, or `None` when the key is missing or expired.
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    /// Stores `value`; a zero `ttl` keeps it until deleted.
    async fn set(&self, key: &str, value: &[u8], ttl: Duration) -> Result<()>;
    /// Removes the keys; missing keys are ignored.
    async fn delete(&self, keys: &[&str]) -> Result<()>;
    /// Adds 1 to the integer at `key` and returns the new value. A missing key starts at 0 and
    /// gets `ttl` (zero = none); an existing key keeps its expiry (a fixed window).
    async fn incr(&self, key: &str, ttl: Duration) -> Result<i64>;
    /// Releases the cache; later calls fail with [`CacheError::Closed`].
    async fn close(&self) -> Result<()>;
}
