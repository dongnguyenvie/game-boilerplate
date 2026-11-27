//! The settings read shared by the use cases: the cached settings row.

use rb_kernel_core::AppError;

use super::UseCases;
use super::cache::{self, SETTINGS_KEY, SETTINGS_TTL};
use crate::domain::Settings;

impl UseCases {
    /// The cached settings, reading (and creating) the row on a miss.
    pub(super) async fn settings(&self) -> Result<Settings, AppError> {
        if let Some(hit) = cache::get::<Settings>(self.cache.as_ref(), SETTINGS_KEY).await {
            return Ok(hit);
        }
        let settings = self
            .repo
            .get_or_create_config(self.db.conn())
            .await
            .map_err(AppError::internal)?;
        cache::set(self.cache.as_ref(), SETTINGS_KEY, &settings, SETTINGS_TTL).await;
        Ok(settings)
    }
}
