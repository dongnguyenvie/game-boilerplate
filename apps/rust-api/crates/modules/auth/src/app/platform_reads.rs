//! The session platforms the users metrics split by; `rb_app` adapts it for the admin
//! dashboard.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_db::Db;

use crate::infra::platforms;

/// Reads the platform of sessions.
pub struct PlatformReadsProvider {
    db: Db,
}

impl PlatformReadsProvider {
    pub(crate) fn new(db: Db) -> Self {
        Self { db }
    }

    /// Members with a session used since `since`, per platform.
    pub async fn active_users_by_platform(
        &self,
        since: DateTime<Utc>,
    ) -> Result<Vec<(String, i64)>, AppError> {
        Ok(platforms::active_users_by_platform(self.db.conn(), since).await?)
    }

    /// The platform of the first session of each member among `user_ids`; members without a
    /// session are missing.
    pub async fn first_platforms(
        &self,
        user_ids: &[String],
    ) -> Result<HashMap<String, String>, AppError> {
        Ok(platforms::first_platforms(self.db.conn(), user_ids)
            .await?
            .into_iter()
            .collect())
    }
}
