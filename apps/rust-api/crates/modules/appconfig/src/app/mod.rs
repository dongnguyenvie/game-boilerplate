//! The use cases, one per file. [`UseCases`] holds what they share (the repository, the pool, the
//! cache, the clock) and each use case is one method in its own file.

mod admin_app_config;
mod admin_legal_document;
mod app_status;
mod audit;
mod cache;
mod consent_versions;
mod legal_document;
mod legal_provider;
mod legal_versions;
pub mod ports;
mod publish_legal_document;
mod reader;
mod update_app_config;

use std::sync::Arc;

use rb_infra_cache::Cache;
use rb_kernel_core::Clock;
use rb_kernel_db::Db;
use rb_kernel_http::{GuardState, Guards};

pub use app_status::Status;
pub use audit::Meta;
pub use consent_versions::Consents;
pub use legal_provider::LegalProvider;
pub use ports::{Audit, Repository};
pub use publish_legal_document::PublishInput;
pub use rb_mod_admin_port::StaffAction;

/// The use cases of the module on their shared components.
pub struct UseCases {
    repo: Arc<dyn Repository>,
    db: Db,
    cache: Arc<dyn Cache>,
    clock: Arc<dyn Clock>,
    audit: Arc<dyn Audit>,
    guards: Arc<Guards>,
}

impl UseCases {
    /// Binds the use cases to their components.
    pub fn new(
        repo: Arc<dyn Repository>,
        db: Db,
        cache: Arc<dyn Cache>,
        clock: Arc<dyn Clock>,
        audit: Arc<dyn Audit>,
        guards: Arc<Guards>,
    ) -> Self {
        Self {
            repo,
            db,
            cache,
            clock,
            audit,
            guards,
        }
    }
}

/// Gives the `AdminAuth` extractor the guards of `Deps`.
impl GuardState for UseCases {
    fn guards(&self) -> &Guards {
        &self.guards
    }
}
