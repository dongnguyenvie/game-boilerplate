use chrono::TimeDelta;
use rb_infra_queue::JobResult;

use super::UseCases;
use super::purge_account::retry;

/// How many overdue purges one sweep re-enqueues.
const SWEEP_LIMIT: i64 = 500;

impl UseCases {
    /// The run of `users.purge-sweep`, hourly: re-enqueues the purges lost by the queue
    /// (restart, retries used up) for accounts past `purge_after` by more than an hour. A duplicate
    /// is harmless.
    pub async fn run_purge_sweep(&self) -> JobResult {
        let before = self.clock.now() - TimeDelta::hours(1);
        let overdue = self
            .repo
            .overdue_purges(self.db.conn(), before, SWEEP_LIMIT)
            .await
            .map_err(|e| retry(e.into()))?;
        let mut n = 0;
        for (id, purge_after) in overdue {
            self.schedule_purge(&id, purge_after).await.map_err(retry)?;
            n += 1;
        }
        if n > 0 {
            tracing::info!(count = n, "purges requeued");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn run_purge_sweep_requeues() {
        use chrono::TimeDelta;
        use rb_kernel_core::Clock;
        let h = Harness::new();
        let now = h.clock.now();
        *h.repo.overdue.lock().unwrap() = vec![
            ("late".into(), now - TimeDelta::hours(5)),
            ("oldest".into(), now - TimeDelta::days(3)),
            ("recent".into(), now - TimeDelta::minutes(30)),
            ("hour".into(), now - TimeDelta::hours(2)),
        ];
        h.cases.run_purge_sweep().await.unwrap();
        assert_eq!(
            h.repo.overdue_asked.lock().unwrap().as_slice(),
            [(now - TimeDelta::hours(1), 500)]
        );
        let jobs = h.queue.jobs.lock().unwrap();
        let users: Vec<String> = jobs
            .iter()
            .map(|j| j.payload["userId"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            users,
            ["oldest", "late", "hour"],
            "oldest first, not the one under an hour"
        );
        assert!(
            jobs.iter()
                .all(|j| j.name == "users.purge-account"
                    && j.delay == Some(std::time::Duration::ZERO))
        );
    }
}
