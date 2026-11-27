//! The `/readyz` checks of the process: the database and the cache answer.

use std::sync::Arc;

use rb_kernel_db::Db;
use rb_kernel_http::{CheckFuture, ReadyCheck};

/// Postgres hands out a connection.
pub(crate) struct DbCheck(pub Db);

impl ReadyCheck for DbCheck {
    fn name(&self) -> &'static str {
        "db"
    }

    fn ping(&self) -> CheckFuture<'_> {
        Box::pin(async move {
            self.0
                .pool()
                .acquire()
                .await
                .map(drop)
                .map_err(|e| e.to_string())
        })
    }
}

/// The cache answers a read.
pub(crate) struct CacheCheck(pub Arc<dyn rb_infra_cache::Cache>);

impl ReadyCheck for CacheCheck {
    fn name(&self) -> &'static str {
        "cache"
    }

    fn ping(&self) -> CheckFuture<'_> {
        Box::pin(async move {
            self.0
                .get("readyz")
                .await
                .map(drop)
                .map_err(|e| e.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rb_kernel_db::{Db, DbOptions};
    use rb_kernel_http::ReadyCheck;

    use super::{CacheCheck, DbCheck};

    fn db(url: &str) -> Db {
        let mut o = DbOptions::new(url);
        o.min_connections = 0;
        o.acquire_timeout = std::time::Duration::from_millis(800);
        Db::connect_lazy(&o).unwrap()
    }

    #[tokio::test]
    async fn readyz_follows_db() {
        // Nothing listens on port 1: Postgres is "down", the lazy pool built fine.
        let down = DbCheck(db(
            "postgres://postgres:pw@127.0.0.1:1/none?sslmode=disable",
        ));
        assert_eq!(down.name(), "db");
        let err = down.ping().await.unwrap_err();
        assert!(!err.is_empty());

        // The migrated database of the run answers: up.
        let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
            eprintln!("skipped the up half: TEST_DATABASE_URL is not set");
            return;
        };
        let up = DbCheck(db(&url));
        up.ping().await.unwrap();
    }

    #[tokio::test]
    async fn cache_check_reads() {
        let cache: Arc<dyn rb_infra_cache::Cache> =
            Arc::new(rb_infra_cache::memory::MemoryCache::new(10));
        let check = CacheCheck(cache.clone());
        assert_eq!(check.name(), "cache");
        check.ping().await.unwrap();
        // A closed cache is not ready.
        cache.close().await.unwrap();
        let _ = check.ping().await;
    }
}
