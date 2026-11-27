//! [`PasswordHashing`]: the async side of [`Hasher`], bounded.
//!
//! One Argon2id run holds its memory cost (64 MiB by default) on a blocking thread and cannot be
//! cancelled once started. [`BoundedHasher`] runs at most `concurrency` of them at once, each on
//! `spawn_blocking` with its permit moved into the blocking closure, so a permit is only released
//! when the hash really ends (a dropped request does not free it early). A caller that waits longer
//! than `max_wait` for a permit gets [`HashError::Busy`] instead of queueing: memory stays at
//! `concurrency` x memory cost, the blocking pool never fills, and shutdown never waits on more than
//! `concurrency` running hashes.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::hasher::{Hasher, HasherError};

/// Default wait for a hashing slot before [`HashError::Busy`].
pub const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(2);

/// Why an async hash or verify failed.
#[derive(Debug, thiserror::Error)]
pub enum HashError {
    /// Every slot stayed taken for `max_wait`: the caller answers 503 and retries later.
    #[error("password hashing is saturated")]
    Busy,
    #[error(transparent)]
    Hasher(#[from] HasherError),
    /// The blocking task panicked or the runtime is shutting down.
    #[error("password hashing task: {0}")]
    Task(String),
}

/// Hashes and verifies passwords from async code without blocking a worker.
#[async_trait]
pub trait PasswordHashing: Send + Sync {
    async fn hash(&self, password: &str) -> Result<String, HashError>;
    /// `Ok(false)` for a wrong password; `Err(Hasher(Malformed))` for a stored value that is no hash.
    async fn verify(&self, password: &str, encoded: &str) -> Result<bool, HashError>;
}

/// Limits of a [`BoundedHasher`].
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    /// Hashes running at once; 0 means the number of CPUs (at least 1).
    pub concurrency: usize,
    /// How long a caller waits for a slot before [`HashError::Busy`].
    pub max_wait: Duration,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            concurrency: 0,
            max_wait: DEFAULT_MAX_WAIT,
        }
    }
}

impl Bounds {
    /// The slot count: `concurrency`, or the CPU count when it is 0.
    pub fn slots(&self) -> usize {
        if self.concurrency > 0 {
            return self.concurrency;
        }
        std::thread::available_parallelism().map_or(1, |n| n.get())
    }
}

/// A [`Hasher`] behind a semaphore of [`Bounds::slots`] permits.
pub struct BoundedHasher {
    inner: Arc<dyn Hasher>,
    permits: Arc<Semaphore>,
    max_wait: Duration,
}

impl BoundedHasher {
    pub fn new(inner: Arc<dyn Hasher>, bounds: Bounds) -> Self {
        Self {
            inner,
            permits: Arc::new(Semaphore::new(bounds.slots())),
            max_wait: bounds.max_wait,
        }
    }

    /// Free slots right now.
    pub fn available(&self) -> usize {
        self.permits.available_permits()
    }

    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Hasher) -> Result<T, HasherError> + Send + 'static,
    ) -> Result<T, HashError> {
        let permit: OwnedSemaphorePermit =
            tokio::time::timeout(self.max_wait, Arc::clone(&self.permits).acquire_owned())
                .await
                .map_err(|_| HashError::Busy)?
                .map_err(|e| HashError::Task(e.to_string()))?;
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || {
            let out = f(&*inner);
            drop(permit);
            out
        })
        .await
        .map_err(|e| HashError::Task(e.to_string()))?
        .map_err(HashError::from)
    }
}

#[async_trait]
impl PasswordHashing for BoundedHasher {
    async fn hash(&self, password: &str) -> Result<String, HashError> {
        let p = password.to_owned();
        self.run(move |h| h.hash(&p)).await
    }

    async fn verify(&self, password: &str, encoded: &str) -> Result<bool, HashError> {
        let (p, e) = (password.to_owned(), encoded.to_owned());
        self.run(move |h| h.verify(&p, &e)).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use super::*;

    /// Sleeps instead of hashing and records the peak of concurrent runs.
    #[derive(Default)]
    struct Slow {
        running: AtomicUsize,
        peak: AtomicUsize,
    }

    impl Hasher for Slow {
        fn hash(&self, password: &str) -> Result<String, HasherError> {
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(150));
            self.running.fetch_sub(1, Ordering::SeqCst);
            Ok(format!("h:{password}"))
        }
        fn verify(&self, password: &str, encoded: &str) -> Result<bool, HasherError> {
            Ok(self.hash(password)? == encoded)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn runs_at_most_the_slots_and_refuses_past_the_wait() {
        let slow = Arc::new(Slow::default());
        let pool = Arc::new(BoundedHasher::new(
            slow.clone(),
            Bounds {
                concurrency: 2,
                max_wait: Duration::from_millis(50),
            },
        ));
        let started = Instant::now();
        let calls: Vec<_> = (0..20)
            .map(|i| {
                let pool = Arc::clone(&pool);
                tokio::spawn(async move { pool.hash(&i.to_string()).await })
            })
            .collect();
        let mut ok = 0;
        let mut busy = 0;
        for c in calls {
            match c.await.unwrap() {
                Ok(_) => ok += 1,
                Err(HashError::Busy) => busy += 1,
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(
            slow.peak.load(Ordering::SeqCst),
            2,
            "never more than the slots"
        );
        assert_eq!(ok, 2, "the two slots ran");
        assert_eq!(busy, 18, "the rest is refused, not queued");
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "refusals are fast: {:?}",
            started.elapsed()
        );
        assert_eq!(pool.available(), 2, "every permit came back");
        assert!(pool.verify("x", "h:x").await.unwrap());
        assert!(!pool.verify("x", "h:y").await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dropped_caller_keeps_its_slot_until_the_hash_ends() {
        let slow = Arc::new(Slow::default());
        let pool = Arc::new(BoundedHasher::new(
            slow.clone(),
            Bounds {
                concurrency: 1,
                max_wait: Duration::from_millis(20),
            },
        ));
        let p = Arc::clone(&pool);
        let first = tokio::spawn(async move { p.hash("a").await });
        tokio::time::sleep(Duration::from_millis(30)).await;
        first.abort();
        assert!(
            matches!(pool.hash("b").await, Err(HashError::Busy)),
            "the aborted request's hash is still running"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(pool.hash("c").await.unwrap(), "h:c");
    }

    #[test]
    fn zero_concurrency_is_the_cpu_count() {
        assert!(Bounds::default().slots() >= 1);
        let b = Bounds {
            concurrency: 3,
            max_wait: DEFAULT_MAX_WAIT,
        };
        assert_eq!(b.slots(), 3);
    }
}
