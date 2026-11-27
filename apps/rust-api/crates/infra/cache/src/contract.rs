//! Shared driver suite (feature `contract`): every driver runs the same cases; the redis driver
//! only when `REDIS_URL` is set. Each case takes a fresh cache and owns its keys.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use crate::{Cache, CacheError};

const NO_TTL: Duration = Duration::ZERO;

/// get/set copy values; a missing key is `None`; an overwrite replaces.
pub async fn get_set_roundtrip(c: &dyn Cache) {
    assert_eq!(c.get("rt:missing").await.unwrap(), None);
    let mut v = b"hello".to_vec();
    c.set("rt:k", &v, NO_TTL).await.unwrap();
    v[0] = b'J'; // the stored value is a copy
    assert_eq!(c.get("rt:k").await.unwrap().unwrap(), b"hello");
    let mut got = c.get("rt:k").await.unwrap().unwrap();
    got[0] = b'X'; // and so is what comes out
    assert_eq!(c.get("rt:k").await.unwrap().unwrap(), b"hello");
    c.set("rt:k", b"second", NO_TTL).await.unwrap();
    assert_eq!(c.get("rt:k").await.unwrap().unwrap(), b"second");
    c.set("rt:empty", b"", NO_TTL).await.unwrap();
    assert_eq!(c.get("rt:empty").await.unwrap(), Some(Vec::new()));
}

/// A ttl expires an entry; a zero ttl keeps it until deleted.
pub async fn ttl_expiry(c: &dyn Cache) {
    c.set("ttl:short", b"x", Duration::from_millis(300))
        .await
        .unwrap();
    c.set("ttl:forever", b"x", NO_TTL).await.unwrap();
    assert!(c.get("ttl:short").await.unwrap().is_some());
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(c.get("ttl:short").await.unwrap(), None);
    assert!(c.get("ttl:forever").await.unwrap().is_some());
    // overwriting without a ttl clears the old expiry
    c.set("ttl:reset", b"1", Duration::from_millis(300))
        .await
        .unwrap();
    c.set("ttl:reset", b"2", NO_TTL).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(c.get("ttl:reset").await.unwrap().unwrap(), b"2");
}

/// delete removes the keys it names and ignores missing ones.
pub async fn delete_missing_keys(c: &dyn Cache) {
    c.delete(&["del:none"]).await.unwrap();
    c.delete(&[]).await.unwrap();
    c.set("del:a", b"1", NO_TTL).await.unwrap();
    c.set("del:b", b"2", NO_TTL).await.unwrap();
    c.set("del:keep", b"3", NO_TTL).await.unwrap();
    c.delete(&["del:a", "del:missing", "del:b"]).await.unwrap();
    assert_eq!(c.get("del:a").await.unwrap(), None);
    assert_eq!(c.get("del:b").await.unwrap(), None);
    assert!(c.get("del:keep").await.unwrap().is_some());
}

/// incr starts at 1, counts up, keeps the expiry of an existing key (a fixed window) and refuses
/// a non-integer value.
pub async fn incr_fixed_window(c: &dyn Cache) {
    assert_eq!(c.incr("inc:a", NO_TTL).await.unwrap(), 1);
    assert_eq!(c.incr("inc:a", NO_TTL).await.unwrap(), 2);
    assert_eq!(
        c.incr("inc:b", NO_TTL).await.unwrap(),
        1,
        "keys count apart"
    );
    assert_eq!(
        c.get("inc:a").await.unwrap().unwrap(),
        b"2",
        "stored as decimal text"
    );

    // the first incr sets the window; later ones must not push it out
    assert_eq!(
        c.incr("inc:w", Duration::from_millis(400)).await.unwrap(),
        1
    );
    assert_eq!(c.incr("inc:w", Duration::from_secs(60)).await.unwrap(), 2);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(c.get("inc:w").await.unwrap(), None, "the window expired");
    assert_eq!(c.incr("inc:w", Duration::from_secs(60)).await.unwrap(), 1);

    c.set("inc:text", b"abc", NO_TTL).await.unwrap();
    assert!(matches!(
        c.incr("inc:text", NO_TTL).await,
        Err(CacheError::NotInteger)
    ));
    assert_eq!(c.get("inc:text").await.unwrap().unwrap(), b"abc");

    // concurrent increments are atomic
    let results = join_all((0..20).map(|_| c.incr("inc:par", NO_TTL)).collect()).await;
    let mut got: Vec<i64> = results.into_iter().map(|r| r.unwrap()).collect();
    got.sort_unstable();
    assert_eq!(got, (1..=20).collect::<Vec<i64>>());
}

/// Polls futures together on the current task (no extra dependency).
async fn join_all<T, F>(futs: Vec<F>) -> Vec<T>
where
    F: std::future::Future<Output = T>,
{
    let mut pinned: Vec<_> = futs.into_iter().map(Box::pin).collect();
    let mut out: Vec<Option<T>> = pinned.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (i, f) in pinned.iter_mut().enumerate() {
            if out[i].is_none() {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => out[i] = Some(v),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    out.into_iter().flatten().collect()
}

/// Every call after `close` fails with `Closed`.
pub async fn closed_fails(c: &dyn Cache) {
    c.set("cl:k", b"v", NO_TTL).await.unwrap();
    c.close().await.unwrap();
    assert!(matches!(c.get("cl:k").await, Err(CacheError::Closed)));
    assert!(matches!(
        c.set("cl:k", b"v", NO_TTL).await,
        Err(CacheError::Closed)
    ));
    assert!(matches!(c.delete(&["cl:k"]).await, Err(CacheError::Closed)));
    assert!(matches!(
        c.incr("cl:n", NO_TTL).await,
        Err(CacheError::Closed)
    ));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::sync::Arc;

    use super::*;

    /// One test per driver for a case; redis runs only with `REDIS_URL`.
    macro_rules! suite {
        ($case:ident) => {
            mod $case {
                use super::*;

                #[cfg(feature = "memory")]
                #[tokio::test]
                async fn memory() {
                    let c: Arc<dyn Cache> = Arc::new(crate::memory::MemoryCache::new(10_000));
                    super::super::$case(c.as_ref()).await;
                }

                #[cfg(feature = "redis")]
                #[tokio::test]
                async fn redis() {
                    let Ok(url) = std::env::var("REDIS_URL") else {
                        eprintln!("skipped: REDIS_URL is not set");
                        return;
                    };
                    let prefix = format!("rbtest:{}:{}:", stringify!($case), std::process::id());
                    let c: Arc<dyn Cache> = Arc::new(
                        crate::redis_driver::RedisCache::connect(&url, &prefix)
                            .await
                            .unwrap(),
                    );
                    super::super::$case(c.as_ref()).await;
                }
            }
        };
    }

    suite!(get_set_roundtrip);
    suite!(ttl_expiry);
    suite!(delete_missing_keys);
    suite!(incr_fixed_window);
    suite!(closed_fails);
}
