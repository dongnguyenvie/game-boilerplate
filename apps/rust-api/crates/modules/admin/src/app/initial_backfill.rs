//! The start-up backfill.

use rb_infra_queue::{EnqueueOptions, QueueExt};

use super::metrics::{METRICS_BACKFILL_DAYS, Metrics};
use crate::domain::jobs::{INITIAL_BACKFILL_ID, METRICS_BACKFILL, MetricsBackfillPayload};

impl Metrics {
    /// Queues the 90-day backfill once when no `daily_metrics` row exists; the job id dedupes
    /// concurrent start-ups while the job waits. A failure is logged, never fatal.
    pub async fn initial_backfill(&self) {
        let empty = match self.repo.metrics_empty(self.db.conn()).await {
            Ok(empty) => empty,
            Err(e) => {
                tracing::warn!(error = %e, "admin: metrics backfill check failed");
                return;
            }
        };
        if !empty {
            return;
        }
        let payload = MetricsBackfillPayload {
            days: METRICS_BACKFILL_DAYS,
        };
        if let Err(e) = self
            .jobs
            .enqueue_json(
                METRICS_BACKFILL,
                &payload,
                EnqueueOptions::new().dedupe_id(INITIAL_BACKFILL_ID),
            )
            .await
        {
            tracing::warn!(error = %e, "admin: metrics backfill enqueue failed");
        }
    }
}
