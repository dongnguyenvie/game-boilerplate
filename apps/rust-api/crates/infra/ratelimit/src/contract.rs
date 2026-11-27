//! Shared driver suite (feature `contract`): the limiter runs on the memory cache and, when
//! `REDIS_URL` is set, on the redis cache.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use crate::{Limiter, Rule};

fn rule(limit: u32, window: Duration) -> Rule {
    Rule { limit, window }
}

/// Allows `limit` hits per window, refuses the next with a `retry_after` inside the window.
pub async fn limit_per_window(l: &dyn Limiter) {
    let r = rule(3, Duration::from_secs(60));
    for left in [2u32, 1, 0] {
        let o = l.allow("lim:a", r).await.unwrap();
        assert!(o.allowed);
        assert_eq!(o.remaining, left);
        assert_eq!(o.retry_after, Duration::ZERO);
    }
    for _ in 0..2 {
        let o = l.allow("lim:a", r).await.unwrap();
        assert!(!o.allowed);
        assert_eq!(o.remaining, 0);
        assert!(o.retry_after > Duration::ZERO && o.retry_after <= r.window);
    }
}

/// Keys count independently; a new window resets the count.
pub async fn keys_and_windows(l: &dyn Limiter) {
    let r = rule(1, Duration::from_millis(600));
    assert!(l.allow("kw:a", r).await.unwrap().allowed);
    assert!(
        l.allow("kw:b", r).await.unwrap().allowed,
        "another key has its own count"
    );
    assert!(!l.allow("kw:a", r).await.unwrap().allowed);
    // windows are aligned to the epoch: after one full window length a fresh one has begun
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        l.allow("kw:a", r).await.unwrap().allowed,
        "a new window starts at zero"
    );
    assert!(!l.allow("kw:a", r).await.unwrap().allowed);
}

/// A limit of 0 or a window of 0 always allows.
pub async fn disabled_rule_allows(l: &dyn Limiter) {
    for r in [rule(0, Duration::from_secs(60)), rule(5, Duration::ZERO)] {
        for _ in 0..10 {
            let o = l.allow("dis:a", r).await.unwrap();
            assert!(o.allowed);
            assert_eq!(o.retry_after, Duration::ZERO);
        }
    }
}

/// After `close` the cache refuses (the limiter owns it).
pub async fn closed_limiter_fails(l: &dyn Limiter) {
    l.close().await.unwrap();
    let r = rule(1, Duration::from_secs(60));
    assert!(matches!(
        l.allow("clo:a", r).await,
        Err(rb_infra_cache::CacheError::Closed)
    ));
    // a disabled rule never reaches the cache
    assert!(
        l.allow("clo:a", rule(0, Duration::from_secs(1)))
            .await
            .unwrap()
            .allowed
    );
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::sync::Arc;

    use rb_infra_cache::Cache;

    use crate::FixedWindow;

    macro_rules! suite {
        ($case:ident) => {
            mod $case {
                use super::*;

                #[tokio::test]
                async fn memory() {
                    let cache: Arc<dyn Cache> =
                        Arc::new(rb_infra_cache::memory::MemoryCache::new(10_000));
                    super::super::$case(&FixedWindow::new(cache, "rl:")).await;
                }

                #[tokio::test]
                async fn redis() {
                    let Ok(url) = std::env::var("REDIS_URL") else {
                        eprintln!("skipped: REDIS_URL is not set");
                        return;
                    };
                    let prefix = format!("rbtest:{}:{}:", stringify!($case), std::process::id());
                    let cache: Arc<dyn Cache> = Arc::new(
                        rb_infra_cache::redis_driver::RedisCache::connect(&url, &prefix)
                            .await
                            .unwrap(),
                    );
                    super::super::$case(&FixedWindow::new(cache, "rl:")).await;
                }
            }
        };
    }

    suite!(limit_per_window);
    suite!(keys_and_windows);
    suite!(disabled_rule_allows);
    suite!(closed_limiter_fails);
}
