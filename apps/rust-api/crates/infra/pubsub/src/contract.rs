//! Shared driver suite (feature `contract`): every driver runs the same cases; the redis driver
//! only when `REDIS_URL` is set. Each case gets a pub/sub built with the
//! buffer it asks for and its own topic names.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::{PubSub, PubSubError, Subscription};

/// Builds a pub/sub with the given subscriber buffer.
pub type Make<'a> =
    &'a (dyn Fn(usize) -> Pin<Box<dyn Future<Output = Box<dyn PubSub>> + Send>> + Sync);

const WAIT: Duration = Duration::from_secs(3);
const QUIET: Duration = Duration::from_millis(300);

async fn next(sub: &mut Subscription) -> Option<Vec<u8>> {
    tokio::time::timeout(WAIT, sub.recv())
        .await
        .expect("a message arrives")
        .map(|m| m.payload)
}

async fn nothing(sub: &mut Subscription) {
    assert!(
        tokio::time::timeout(QUIET, sub.recv()).await.is_err(),
        "no message expected"
    );
}

/// Every subscriber of a topic receives a published message, in order.
pub async fn fan_out_to_every_subscriber(make: Make<'_>) {
    let ps = make(0).await;
    let mut a = ps.subscribe("fan").await.unwrap();
    let mut b = ps.subscribe("fan").await.unwrap();
    ps.publish("fan", b"one").await.unwrap();
    ps.publish("fan", b"two").await.unwrap();
    for sub in [&mut a, &mut b] {
        let m = tokio::time::timeout(WAIT, sub.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(m.topic, "fan");
        assert_eq!(m.payload, b"one");
        assert_eq!(next(sub).await.unwrap(), b"two");
    }
    // publishing with nobody listening is fine
    ps.publish("nobody", b"x").await.unwrap();
    // a dropped subscriber does not disturb the rest
    drop(a);
    ps.publish("fan", b"three").await.unwrap();
    assert_eq!(next(&mut b).await.unwrap(), b"three");
    ps.close().await.unwrap();
}

/// A subscriber of another topic receives nothing.
pub async fn topics_are_isolated(make: Make<'_>) {
    let ps = make(0).await;
    let mut a = ps.subscribe("iso:a").await.unwrap();
    let mut b = ps.subscribe("iso:b").await.unwrap();
    ps.publish("iso:a", b"for a").await.unwrap();
    assert_eq!(next(&mut a).await.unwrap(), b"for a");
    nothing(&mut b).await;
    ps.close().await.unwrap();
}

/// A full buffer drops messages and publish never blocks (at most once).
pub async fn slow_subscriber_misses_messages(make: Make<'_>) {
    let ps = make(2).await;
    let mut slow = ps.subscribe("slow").await.unwrap();
    const SENT: usize = 300;
    tokio::time::timeout(WAIT, async {
        for i in 0..SENT {
            ps.publish("slow", i.to_string().as_bytes()).await.unwrap();
        }
    })
    .await
    .expect("publish never blocks on a slow subscriber");
    tokio::time::sleep(QUIET).await;
    let mut got = Vec::new();
    while let Ok(Some(m)) = tokio::time::timeout(QUIET, slow.recv()).await {
        got.push(
            String::from_utf8(m.payload)
                .unwrap()
                .parse::<usize>()
                .unwrap(),
        );
    }
    assert!(!got.is_empty(), "some messages arrive");
    assert!(
        got.len() < SENT,
        "the slow subscriber missed messages: {}",
        got.len()
    );
    assert!(
        got.windows(2).all(|w| w[0] < w[1]),
        "order kept, no duplicates"
    );
    ps.close().await.unwrap();
}

/// `close` ends subscriptions; later calls fail with `Closed`.
pub async fn close_ends_subscriptions(make: Make<'_>) {
    let ps = make(0).await;
    let mut sub = ps.subscribe("closing").await.unwrap();
    ps.close().await.unwrap();
    let end = tokio::time::timeout(WAIT, sub.recv())
        .await
        .expect("recv returns");
    assert!(end.is_none(), "the subscription ended");
    assert!(matches!(
        ps.publish("closing", b"x").await,
        Err(PubSubError::Closed)
    ));
    assert!(matches!(
        ps.subscribe("closing").await,
        Err(PubSubError::Closed)
    ));

    // closing a Subscription by hand ends only that subscription
    let ps = make(0).await;
    let mut a = ps.subscribe("hand").await.unwrap();
    let mut b = ps.subscribe("hand").await.unwrap();
    a.close();
    ps.publish("hand", b"x").await.unwrap();
    assert_eq!(next(&mut b).await.unwrap(), b"x");
    // a closed receiver may still drain what was buffered, then ends
    while tokio::time::timeout(WAIT, a.recv())
        .await
        .unwrap()
        .is_some()
    {}
    ps.close().await.unwrap();
}

/// Dropped and closed subscriptions release what the driver held for them: no task per
/// subscription survives it, and the rest keep working (no leak under socket churn).
pub async fn dropped_subscriptions_release_everything(make: Make<'_>) {
    let ps = make(0).await;
    let metrics = tokio::runtime::Handle::current().metrics();
    // Warm up: what the driver keeps per process (a connection, its reader) is the baseline.
    drop(ps.subscribe("churn:warm").await.unwrap());
    tokio::time::sleep(QUIET).await;
    let baseline = metrics.num_alive_tasks();

    let mut shared = ps.subscribe("churn:shared").await.unwrap();
    for i in 0..1000 {
        let a = ps.subscribe(&format!("churn:{i}")).await.unwrap();
        let mut b = ps.subscribe("churn:shared").await.unwrap();
        if i % 2 == 0 {
            drop(a);
            b.close();
        } else {
            drop(b);
            drop(a);
        }
    }
    // Nothing waits on the dropped ones; the subscriber kept all along still receives.
    ps.publish("churn:shared", b"still").await.unwrap();
    assert_eq!(next(&mut shared).await.unwrap(), b"still");
    drop(shared);
    tokio::time::sleep(QUIET).await;
    let alive = metrics.num_alive_tasks();
    assert!(
        alive <= baseline,
        "tasks left behind by dropped subscriptions: {alive} alive, baseline {baseline}"
    );
    ps.close().await.unwrap();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn memory(buffer: usize) -> Pin<Box<dyn Future<Output = Box<dyn PubSub>> + Send>> {
        Box::pin(
            async move { Box::new(crate::memory::MemoryPubSub::new(buffer)) as Box<dyn PubSub> },
        )
    }

    #[cfg(feature = "redis")]
    fn redis_url() -> Option<String> {
        let url = std::env::var("REDIS_URL").ok().filter(|u| !u.is_empty());
        if url.is_none() {
            eprintln!("skipped: REDIS_URL is not set");
        }
        url
    }

    #[cfg(feature = "redis")]
    fn redis(
        url: String,
        prefix: String,
    ) -> impl Fn(usize) -> Pin<Box<dyn Future<Output = Box<dyn PubSub>> + Send>> + Sync {
        move |buffer| {
            let (url, prefix) = (url.clone(), prefix.clone());
            Box::pin(async move {
                Box::new(
                    crate::redis_driver::RedisPubSub::connect(&url, &prefix, buffer)
                        .await
                        .unwrap(),
                ) as Box<dyn PubSub>
            })
        }
    }

    macro_rules! suite {
        ($case:ident) => {
            mod $case {
                use super::*;

                #[cfg(feature = "memory")]
                #[tokio::test]
                async fn memory() {
                    super::super::$case(&super::memory).await;
                }

                #[cfg(feature = "redis")]
                #[tokio::test]
                async fn redis() {
                    let Some(url) = redis_url() else { return };
                    let prefix = format!("rbtest:{}:{}:", stringify!($case), std::process::id());
                    super::super::$case(&super::redis(url, prefix)).await;
                }
            }
        };
    }

    suite!(fan_out_to_every_subscriber);
    suite!(topics_are_isolated);
    suite!(slow_subscriber_misses_messages);
    suite!(close_ends_subscriptions);
    suite!(dropped_subscriptions_release_everything);

    /// Memory: a topic's channel goes with its last subscriber.
    #[tokio::test]
    async fn memory_drops_empty_topics() {
        let ps = crate::memory::MemoryPubSub::new(0);
        for i in 0..1000 {
            let a = ps.subscribe(&format!("t{i}")).await.unwrap();
            let b = ps.subscribe(&format!("t{i}")).await.unwrap();
            drop(a);
            assert_eq!(ps.topic_count(), 1, "one subscriber left");
            drop(b);
        }
        assert_eq!(ps.topic_count(), 0);
    }

    /// Redis: one subscribe connection serves every channel, `UNSUBSCRIBE` follows the last
    /// subscriber, and the connection closes once unused.
    #[cfg(feature = "redis")]
    #[tokio::test]
    async fn redis_one_shared_connection_released_when_unused() {
        use crate::redis_driver::RedisPubSub;
        let Some(url) = redis_url() else { return };
        let prefix = format!("rbtest:shared:{}:", std::process::id());
        let ps = RedisPubSub::connect_with(&url, &prefix, 0, Duration::from_millis(200))
            .await
            .unwrap();
        let mut admin = redis::Client::open(url.as_str())
            .unwrap()
            .get_multiplexed_async_connection()
            .await
            .unwrap();
        let numsub = |conn: &mut redis::aio::MultiplexedConnection, channels: Vec<String>| {
            let mut conn = conn.clone();
            async move {
                let counts: Vec<(String, i64)> = redis::cmd("PUBSUB")
                    .arg("NUMSUB")
                    .arg(&channels)
                    .query_async(&mut conn)
                    .await
                    .unwrap();
                counts.iter().map(|(_, n)| n).sum::<i64>()
            }
        };
        let channels = |names: &[&str]| -> Vec<String> {
            names.iter().map(|n| format!("{prefix}{n}")).collect()
        };

        // Many subscribers on many channels: still one connection, one Redis subscriber each.
        let mut subs = Vec::new();
        for i in 0..200 {
            subs.push(ps.subscribe(&format!("c{}", i % 20)).await.unwrap());
        }
        assert_eq!(ps.subscribe_connections_opened(), 1);
        assert!(ps.subscribe_connected());
        let names: Vec<String> = (0..20).map(|i| format!("c{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(numsub(&mut admin, channels(&refs)).await, 20);
        ps.publish("c3", b"hi").await.unwrap();
        assert_eq!(next(&mut subs[3]).await.unwrap(), b"hi");
        assert_eq!(next(&mut subs[23]).await.unwrap(), b"hi");

        // Churn: subscribe and drop 1,000 times; no new connection, nothing left subscribed.
        for i in 0..1000 {
            drop(ps.subscribe(&format!("churn{i}")).await.unwrap());
        }
        assert_eq!(ps.subscribe_connections_opened(), 1);
        drop(subs);
        // Every drop reached Redis (ordered behind a subscribe that round-trips).
        drop(ps.subscribe("barrier").await.unwrap());
        let churn: Vec<String> = (0..1000).map(|i| format!("churn{i}")).collect();
        let mut all: Vec<&str> = churn.iter().map(String::as_str).collect();
        all.extend(refs.iter().copied());
        assert_eq!(numsub(&mut admin, channels(&all)).await, 0);

        // Unused: the connection closes after the idle delay, and reopens on demand.
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(!ps.subscribe_connected(), "closed when unused");
        let mut again = ps.subscribe("again").await.unwrap();
        assert_eq!(ps.subscribe_connections_opened(), 2);
        ps.publish("again", b"back").await.unwrap();
        assert_eq!(next(&mut again).await.unwrap(), b"back");
        ps.close().await.unwrap();
        assert!(!ps.subscribe_connected());
    }

    /// A message crosses two instances of one prefix, not of another.
    #[cfg(feature = "redis")]
    #[tokio::test]
    async fn redis_fan_out_across_processes() {
        let Some(url) = redis_url() else { return };
        let base = format!("rbtest:xproc:{}", std::process::id());
        let connect = |prefix: String| {
            let url = url.clone();
            async move {
                crate::redis_driver::RedisPubSub::connect(&url, &prefix, 0)
                    .await
                    .unwrap()
            }
        };
        let (p1, p2, other) = (
            connect(format!("{base}:a:")).await,
            connect(format!("{base}:a:")).await,
            connect(format!("{base}:b:")).await,
        );
        let mut on_p2 = p2.subscribe("t").await.unwrap();
        let mut on_other = other.subscribe("t").await.unwrap();
        p1.publish("t", b"across").await.unwrap();
        assert_eq!(next(&mut on_p2).await.unwrap(), b"across");
        nothing(&mut on_other).await;
        for p in [p1, p2, other] {
            p.close().await.unwrap();
        }
    }
}
