use rb_kernel_core::AppError;

use super::UseCases;
use crate::domain::Settings;

impl UseCases {
    /// The settings as the console sees them.
    pub async fn admin_app_config(&self) -> Result<Settings, AppError> {
        self.settings().await
    }
}
