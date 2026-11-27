//! Redis driver (`CACHE_DRIVER=redis`): one string key per entry under a key prefix (config
//! `REDIS_KEY_PREFIX`), expiry by PX, `incr` as one Lua script so the first hit's window is kept.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use deadpool_redis::{Config, Connection, Pool, Runtime};
use redis::AsyncCommands;

use crate::{Cache, CacheError, Result};

/// Adds 1 and sets the expiry only when the key has none (a fixed window).
const INCR_SCRIPT: &str = "local n = redis.call('INCR', KEYS[1])
if tonumber(ARGV[1]) > 0 and redis.call('PTTL', KEYS[1]) < 0 then
  redis.call('PEXPIRE', KEYS[1], ARGV[1])
end
return n";

fn backend(e: impl std::fmt::Display) -> CacheError {
    CacheError::Backend(e.to_string())
}

/// Redis-backed [`Cache`].
pub struct RedisCache {
    pool: Pool,
    prefix: String,
    closed: AtomicBool,
}

impl RedisCache {
    /// Connects to `url` (`redis://` or `rediss://`) and pings it; every key is `prefix + key`.
    pub async fn connect(url: &str, prefix: &str) -> Result<Self> {
        let pool = Config::from_url(url)
            .create_pool(Some(Runtime::Tokio1))
            .map_err(backend)?;
        let mut conn = pool.get().await.map_err(backend)?;
        redis::cmd("PING")
            .query_async::<()>(&mut conn)
            .await
            .map_err(backend)?;
        Ok(Self {
            pool,
            prefix: prefix.to_owned(),
            closed: AtomicBool::new(false),
        })
    }

    async fn conn(&self) -> Result<Connection> {
        if self.closed.load(Ordering::Acquire) {
            return Err(CacheError::Closed);
        }
        self.pool.get().await.map_err(backend)
    }

    fn key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }
}

/// Whole milliseconds, a positive ttl rounded up to at least 1 (Redis stores milliseconds).
fn ttl_millis(ttl: Duration) -> u64 {
    if ttl.is_zero() {
        0
    } else {
        u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1)
    }
}

#[async_trait]
impl Cache for RedisCache {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let mut c = self.conn().await?;
        c.get(self.key(key)).await.map_err(backend)
    }

    async fn set(&self, key: &str, value: &[u8], ttl: Duration) -> Result<()> {
        let mut c = self.conn().await?;
        let k = self.key(key);
        match ttl_millis(ttl) {
            0 => c.set::<_, _, ()>(k, value).await,
            ms => c.pset_ex::<_, _, ()>(k, value, ms).await,
        }
        .map_err(backend)
    }

    async fn delete(&self, keys: &[&str]) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut c = self.conn().await?;
        let ks: Vec<String> = keys.iter().map(|k| self.key(k)).collect();
        c.del::<_, ()>(ks).await.map_err(backend)
    }

    async fn incr(&self, key: &str, ttl: Duration) -> Result<i64> {
        let mut c = self.conn().await?;
        redis::Script::new(INCR_SCRIPT)
            .key(self.key(key))
            .arg(ttl_millis(ttl))
            .invoke_async::<i64>(&mut c)
            .await
            .map_err(|e| {
                if e.to_string().contains("not an integer") {
                    CacheError::NotInteger
                } else {
                    backend(e)
                }
            })
    }

    async fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::Release);
        self.pool.close();
        Ok(())
    }
}
