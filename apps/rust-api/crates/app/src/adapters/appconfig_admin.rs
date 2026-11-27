//! `rb_mod_appconfig` records its staff actions through the admin module's audit provider.

use std::sync::Arc;

use async_trait::async_trait;
use rb_kernel_core::AppError;
use rb_kernel_db::Tx;
use rb_kernel_platform::Deps;
use rb_mod_admin::app::{AuditProvider, AuditRecorder};
use rb_mod_appconfig::app::{Audit, StaffAction};

/// The admin `AuditProvider` as appconfig's [`Audit`].
pub struct AppConfigAdmin {
    audit: Arc<dyn AuditProvider>,
}

impl AppConfigAdmin {
    pub fn new(deps: &Deps) -> Self {
        Self {
            audit: Arc::new(AuditRecorder::new(deps.audit.clone(), deps.clock.clone())),
        }
    }
}

#[async_trait]
impl Audit for AppConfigAdmin {
    async fn record(&self, tx: &mut Tx<'_>, action: StaffAction) -> Result<(), AppError> {
        self.audit.record(tx, action).await
    }
}
