use rb_kernel_core::AppError;

use super::UseCases;
use super::exports::DataExport;

impl UseCases {
    /// The member's latest export, or `None`.
    pub async fn my_data_export(&self, user_id: &str) -> Result<Option<DataExport>, AppError> {
        Ok(self
            .exports_repo
            .latest_export(self.db.conn(), user_id)
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn my_data_export_latest() {
        use crate::app::DataExportRepository;
        use crate::infra::PgDataExports;
        let Some((h, db)) = Harness::pg() else { return };
        let id = seed_member(&db, "ACTIVE").await;
        assert!(h.cases.my_data_export(&id).await.unwrap().is_none());
        let now = chrono::Utc::now();
        let (old, new) = (
            rb_kernel_core::ids::new_string(),
            rb_kernel_core::ids::new_string(),
        );
        PgDataExports
            .create_export(db.conn(), &old, &id, now - chrono::Duration::hours(2))
            .await
            .unwrap();
        PgDataExports
            .create_export(db.conn(), &new, &id, now - chrono::Duration::hours(1))
            .await
            .unwrap();
        assert_eq!(h.cases.my_data_export(&id).await.unwrap().unwrap().id, new);
        // Any status counts: a FAILED newest row is still the one returned.
        PgDataExports
            .mark_export_failed(db.conn(), &new)
            .await
            .unwrap();
        let got = h.cases.my_data_export(&id).await.unwrap().unwrap();
        assert_eq!(
            (got.id.as_str(), got.status.as_str()),
            (new.as_str(), "FAILED")
        );
    }
}
