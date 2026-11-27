use rb_kernel_core::{AppError, codes};
use serde_json::{Value, json};

use super::cache::SETTINGS_KEY;
use super::{Meta, UseCases};
use crate::domain::{
    AUDIT_ACTION_CONFIG_UPDATE, AUDIT_ENTITY_APP_CONFIG, CONFIG_ROW_ID, Settings, SettingsChanges,
};

fn state(s: &Settings) -> Value {
    json!(s)
}

impl UseCases {
    /// Changes the settings and audits it; the public config reads the new value at
    /// once because the cached snapshot is dropped.
    pub async fn update_app_config(
        &self,
        actor_id: &str,
        changes: SettingsChanges,
        meta: Meta,
    ) -> Result<Settings, AppError> {
        if !changes.validate() {
            return Err(AppError::bad_request(codes::INVALID_VERSION, ""));
        }
        let before = self.settings().await?;
        let mut tx = self.db.begin().await.map_err(AppError::internal)?;
        let after = match self
            .repo
            .save_config(tx.conn(), &changes, actor_id)
            .await
            .map_err(AppError::internal)
        {
            Ok(row) => row,
            Err(e) => {
                let _ = tx.rollback().await;
                return Err(e);
            }
        };
        if let Err(e) = self
            .record(
                &mut tx,
                actor_id,
                AUDIT_ACTION_CONFIG_UPDATE,
                AUDIT_ENTITY_APP_CONFIG,
                CONFIG_ROW_ID,
                Some(state(&before)),
                Some(state(&after)),
                &meta,
            )
            .await
        {
            let _ = tx.rollback().await;
            return Err(e);
        }
        tx.commit().await.map_err(AppError::internal)?;
        let _ = self.cache.delete(&[SETTINGS_KEY]).await;
        Ok(after)
    }
}
