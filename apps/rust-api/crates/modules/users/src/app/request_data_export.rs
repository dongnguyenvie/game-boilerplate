use rb_kernel_core::AppError;
use rb_kernel_core::enums::DataExportStatus;

use super::UseCases;
use super::exports::{DataExport, export_rate_limited};
use crate::domain::jobs::{BuildDataExportPayload, EXPORT_COOLDOWN_HOURS};

impl UseCases {
    /// One request per 24 hours; a failed one does not count. Queues the build.
    pub async fn request_data_export(&self, user_id: &str) -> Result<DataExport, AppError> {
        let now = self.clock.now();
        if let Some(last) = self
            .exports_repo
            .latest_counted_export(self.db.conn(), user_id)
            .await?
        {
            let retry_at = last.requested_at + chrono::TimeDelta::hours(EXPORT_COOLDOWN_HOURS);
            if retry_at > now {
                return Err(export_rate_limited(retry_at));
            }
        }
        let id = rb_kernel_core::ids::new_string();
        self.exports_repo
            .create_export(self.db.conn(), &id, user_id, now)
            .await?;
        self.enqueue_build_data_export(&BuildDataExportPayload {
            export_id: id.clone(),
        })
        .await?;
        tracing::info!(user_id, export_id = %id, "data_export_requested");
        Ok(DataExport {
            id,
            user_id: user_id.to_owned(),
            status: DataExportStatus::Pending.as_str().to_owned(),
            requested_at: now,
            ready_at: None,
            expires_at: None,
            storage_key: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn request_data_export_rules() {
        use chrono::TimeDelta;
        use std::time::Duration;
        let h = Harness::new();
        let first = h.cases.request_data_export("u1").await.unwrap();
        assert_eq!(first.status, "PENDING");
        {
            let jobs = h.queue.jobs.lock().unwrap();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].name, "users.build-data-export");
            assert_eq!(
                jobs[0].dedupe_id.as_deref(),
                Some(format!("users.build-data-export:{}", first.id).as_str())
            );
            assert_eq!(jobs[0].payload, serde_json::json!({"exportId": first.id}));
        }
        assert_eq!(h.exports.rows.lock().unwrap().len(), 1);

        h.clock.advance(Duration::from_secs(23 * 3600));
        let e = h.cases.request_data_export("u1").await.unwrap_err();
        assert_eq!(e.code(), rb_kernel_core::codes::EXPORT_RATE_LIMITED);
        assert!(e.extra().get("retryAt").is_some_and(|v| v.is_string()));
        assert_eq!(
            h.exports.rows.lock().unwrap().len(),
            1,
            "a refusal inserts nothing"
        );
        // another member is not limited
        h.cases.request_data_export("u2").await.unwrap();

        // a FAILED request does not count
        h.exports.rows.lock().unwrap()[0].status = "FAILED".into();
        h.cases.request_data_export("u1").await.unwrap();

        // 24 hours after the last counted one it is allowed again
        h.clock
            .advance(Duration::from_secs(24 * 3600) + Duration::from_secs(1));
        h.cases.request_data_export("u1").await.unwrap();
        let _ = TimeDelta::zero();
    }
}
