use rb_infra_queue::{JobError, JobResult};
use rb_infra_storage::StorageError;

use super::UseCases;

/// How many due exports one run expires.
const EXPIRY_LIMIT: i64 = 200;

impl UseCases {
    /// The run of `users.export-expiry`, hourly: expired files are deleted from storage;
    /// the row stays. Idempotent: a tick can run twice.
    pub async fn run_export_expiry(&self) -> JobResult {
        let fail = |e: &dyn std::fmt::Display| JobError::retry(e.to_string());
        let due = self
            .exports_repo
            .due_exports(self.db.conn(), self.clock.now(), EXPIRY_LIMIT)
            .await
            .map_err(|e| fail(&e))?;
        for r in due {
            if let Some(key) = &r.storage_key {
                match self.storage.delete(key).await {
                    Ok(()) | Err(StorageError::NotFound) => {}
                    Err(e) => return Err(fail(&e)),
                }
            }
            self.exports_repo
                .mark_export_expired(self.db.conn(), &r.id)
                .await
                .map_err(|e| fail(&e))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn run_export_expiry_idempotent() {
        use crate::app::DataExport;
        use chrono::TimeDelta;
        use rb_kernel_core::Clock;
        let h = Harness::new();
        let now = h.clock.now();
        let row = |id: &str, status: &str, expires: TimeDelta| DataExport {
            id: id.into(),
            user_id: "u1".into(),
            status: status.into(),
            requested_at: now - TimeDelta::days(8),
            ready_at: Some(now - TimeDelta::days(8)),
            expires_at: Some(now + expires),
            storage_key: Some(format!("exports/u1/{id}.zip")),
        };
        h.exports.rows.lock().unwrap().extend([
            row("due", "READY", -TimeDelta::hours(1)),
            row("fresh", "READY", TimeDelta::days(2)),
        ]);
        h.storage
            .upload("exports/u1/due.zip", b"zip".to_vec(), "application/zip");
        h.storage
            .upload("exports/u1/fresh.zip", b"zip".to_vec(), "application/zip");

        h.cases.run_export_expiry().await.unwrap();
        assert!(!h.storage.contains("exports/u1/due.zip"));
        assert!(h.storage.contains("exports/u1/fresh.zip"));
        {
            let rows = h.exports.rows.lock().unwrap();
            let due = rows.iter().find(|r| r.id == "due").unwrap();
            assert_eq!(
                (due.status.as_str(), due.storage_key.as_deref()),
                ("EXPIRED", None)
            );
            assert_eq!(
                rows.iter().find(|r| r.id == "fresh").unwrap().status,
                "READY"
            );
        }
        h.cases.run_export_expiry().await.unwrap();
        assert_eq!(
            h.exports.expired.lock().unwrap().as_slice(),
            ["due"],
            "a second run is a no-op"
        );
    }
}
