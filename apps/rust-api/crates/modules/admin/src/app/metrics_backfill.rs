//! `admin.metrics-backfill`.

use rb_infra_queue::{JobError, JobResult};

use super::metrics::{DATE_LAYOUT, METRICS_BACKFILL_DAYS, Metrics};
use crate::domain::jobs::MetricsBackfillPayload;

impl Metrics {
    /// Recomputes the last `payload.days` days, oldest first: event metrics for every day,
    /// snapshots only for yesterday. A payload without a positive `days` takes the default.
    pub async fn run_metrics_backfill(&self, payload: MetricsBackfillPayload) -> JobResult {
        let days = if payload.days > 0 {
            payload.days
        } else {
            METRICS_BACKFILL_DAYS
        };
        let last = self.yesterday();
        for back in (0..days).rev() {
            let date = last - chrono::Duration::days(back);
            self.compute_day(&date.format(DATE_LAYOUT).to_string(), back == 0)
                .await
                .map_err(|e| JobError::retry(e.to_string()))?;
        }
        Ok(())
    }
}
