//! The staff-account reads for a notifications module (none is in this repository).

use std::sync::Arc;

use rb_kernel_core::AppError;

use super::UseCases;

/// The provider other modules adapt: the staff-account reads of notifications.
pub struct NotificationsReadsProvider {
    cases: Arc<UseCases>,
}

impl NotificationsReadsProvider {
    pub fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }
}

impl NotificationsReadsProvider {
    /// The address of the staff account, `None` when there is none.
    pub async fn admin_email(&self, admin_id: &str) -> Result<Option<String>, AppError> {
        let a = self
            .cases
            .repo
            .account(self.cases.db.conn(), admin_id)
            .await?;
        Ok(a.map(|a| a.email))
    }
}
