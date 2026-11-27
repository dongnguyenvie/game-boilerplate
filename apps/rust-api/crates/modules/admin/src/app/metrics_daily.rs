//! `admin.metrics-daily`.

use rb_infra_queue::{JobError, JobResult};

use super::metrics::{DATE_LAYOUT, Metrics};

impl Metrics {
    /// Aggregates yesterday with its snapshots and rewrites the day before. Idempotent: a tick
    /// can run twice.
    pub async fn run_metrics_daily(&self) -> JobResult {
        let day = self.yesterday();
        self.compute_day(&day.format(DATE_LAYOUT).to_string(), true)
            .await
            .map_err(|e| JobError::retry(e.to_string()))?;
        let before = day - chrono::Duration::days(1);
        self.compute_day(&before.format(DATE_LAYOUT).to_string(), false)
            .await
            .map_err(|e| JobError::retry(e.to_string()))
    }
}
