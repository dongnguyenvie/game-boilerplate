//! The session read for a subscriptions module (none is in this repository).

use std::sync::Arc;

use rb_kernel_core::AppError;

use super::UseCases;

/// Whether two members shared a device.
pub struct SubscriptionsReadsProvider {
    cases: Arc<UseCases>,
}

impl SubscriptionsReadsProvider {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }

    /// Whether the two members were ever signed in on the same device id.
    pub async fn shares_device(&self, a: &str, b: &str) -> Result<bool, AppError> {
        Ok(self
            .cases
            .repo
            .shares_device(self.cases.db.conn(), a, b)
            .await?)
    }
}
