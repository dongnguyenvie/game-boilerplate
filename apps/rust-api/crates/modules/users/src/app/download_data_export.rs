use rb_kernel_core::AppError;
use rb_kernel_core::enums::DataExportStatus;

use super::UseCases;
use super::exports::{export_expired, export_not_ready};
use crate::domain::jobs::EXPORT_DOWNLOAD_URL_TTL;
use crate::domain::not_found;

impl UseCases {
    /// A storage URL valid 5 minutes for the member's own, ready export.
    pub async fn download_data_export(&self, user_id: &str, id: &str) -> Result<String, AppError> {
        let row = self
            .exports_repo
            .find_export(self.db.conn(), id)
            .await?
            .filter(|r| r.user_id == user_id)
            .ok_or_else(not_found)?;
        if row.status == DataExportStatus::Expired.as_str()
            || row.expires_at.is_some_and(|t| t <= self.clock.now())
        {
            return Err(export_expired());
        }
        let key = match row.storage_key {
            Some(k) if row.status == DataExportStatus::Ready.as_str() => k,
            _ => return Err(export_not_ready()),
        };
        self.storage
            .presign_get(&key, EXPORT_DOWNLOAD_URL_TTL)
            .await
            .map_err(AppError::internal)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn download_data_export_rules() {
        use crate::app::DataExport;
        use chrono::TimeDelta;
        use rb_kernel_core::codes;
        let h = Harness::new();
        let now = h.clock.now();
        let row = |id: &str,
                   user: &str,
                   status: &str,
                   expires: Option<chrono::DateTime<chrono::Utc>>,
                   key: Option<&str>| DataExport {
            id: id.into(),
            user_id: user.into(),
            status: status.into(),
            requested_at: now - TimeDelta::hours(1),
            ready_at: None,
            expires_at: expires,
            storage_key: key.map(Into::into),
        };
        let soon = Some(now + TimeDelta::days(1));
        h.exports.rows.lock().unwrap().extend([
            row("ok", "u1", "READY", soon, Some("exports/u1/ok.zip")),
            row("theirs", "u2", "READY", soon, Some("exports/u2/theirs.zip")),
            row("expired", "u1", "EXPIRED", soon, None),
            row(
                "late",
                "u1",
                "READY",
                Some(now),
                Some("exports/u1/late.zip"),
            ),
            row("pending", "u1", "PENDING", None, None),
            row("failed", "u1", "FAILED", None, None),
        ]);
        for id in ["theirs", "unknown"] {
            assert_eq!(
                h.cases
                    .download_data_export("u1", id)
                    .await
                    .unwrap_err()
                    .status(),
                404,
                "{id}"
            );
        }
        for id in ["expired", "late"] {
            assert_eq!(
                h.cases
                    .download_data_export("u1", id)
                    .await
                    .unwrap_err()
                    .code(),
                codes::EXPORT_EXPIRED,
                "{id}"
            );
        }
        for id in ["pending", "failed"] {
            assert_eq!(
                h.cases
                    .download_data_export("u1", id)
                    .await
                    .unwrap_err()
                    .code(),
                codes::EXPORT_NOT_READY,
                "{id}"
            );
        }
        let url = h.cases.download_data_export("u1", "ok").await.unwrap();
        assert!(url.contains("exports/u1/ok.zip"), "{url}");
    }
}
