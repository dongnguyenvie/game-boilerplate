//! The use cases of the users module, one per file. [`UseCases`] holds what they share and each use
//! case is one method in its own file; the traits they need are declared in [`ports`], so a use
//! case never sees sqlx.

pub mod accounts;
mod admin_directory;
mod auth_members;
mod build_data_export;
mod chats_reads;
mod complete_onboarding;
mod confirm_email_change;
mod confirm_phone_change;
mod consent;
mod contact_change;
mod delete_account;
mod download_data_export;
mod export_expiry;
pub mod exports;
mod link_identity;
mod me;
mod member;
mod member_metrics;
mod members;
mod my_data_export;
mod my_identities;
mod notifications_reads;
pub mod ports;
mod publish_deleted;
mod publish_onboarded;
mod publish_purged;
mod publish_restored;
mod purge_account;
mod purge_sweep;
mod request_data_export;
mod request_email_change;
mod request_phone_change;
mod restore_account;
mod revoke_apple_grant;
mod safety_reads;
mod subscriptions_reads;
mod support_reads;
mod unlink_identity;
mod update_locale;
mod update_onboarding;

#[cfg(test)]
pub(crate) mod testing;

use std::sync::Arc;

use rb_infra_cache::Cache;
use rb_infra_events::Publisher;
use rb_infra_mailer::TemplatedMailer;
use rb_infra_observability::Analytics;
use rb_infra_queue::Queue;
use rb_infra_ratelimit::Limiter;
use rb_infra_storage::ObjectStore;
use rb_kernel_core::Clock;
use rb_kernel_db::Db;
use rb_kernel_http::{GuardState, Guards};

pub use accounts::{Accounts, AppleGrant};
pub use admin_directory::{AdminDirectoryProvider, AdminListItem, AdminSearch};
pub use auth_members::AuthMembersProvider;
pub use chats_reads::ChatsReadsProvider;
pub use contact_change::ContactChangeRequest;
pub use delete_account::AccountDeletion;
pub use exports::{DataExport, DataExportRepository, ExportFile};
pub use me::Me;
pub use member_metrics::MemberMetricsProvider;
pub use members::MemberRow;
pub use my_identities::MemberIdentity;
pub use notifications_reads::NotificationsReadsProvider;
pub use ports::{
    AdminUserQuery, ConsentCheck, Consumers, DirectoryCursor, DirectoryQuery, Repository,
};
pub use safety_reads::SafetyReadsProvider;
pub use subscriptions_reads::SubscriptionsReadsProvider;
pub use support_reads::SupportReadsProvider;

/// The use cases of the module on their shared components.
pub struct UseCases {
    repo: Arc<dyn Repository>,
    db: Db,
    clock: Arc<dyn Clock>,
    jobs: Arc<dyn Queue>,
    limiter: Arc<dyn Limiter>,
    storage: Arc<dyn ObjectStore>,
    events: Arc<dyn Publisher>,
    analytics: Arc<dyn Analytics>,
    guards: Arc<Guards>,
    consumers: Consumers,
    exports_repo: Arc<dyn DataExportRepository>,
    mail: Arc<TemplatedMailer>,
    cache: Arc<dyn Cache>,
    public_web_url: String,
}

/// What [`UseCases::new`] binds the use cases to.
pub struct Components {
    pub repo: Arc<dyn Repository>,
    pub db: Db,
    pub clock: Arc<dyn Clock>,
    pub jobs: Arc<dyn Queue>,
    pub limiter: Arc<dyn Limiter>,
    pub storage: Arc<dyn ObjectStore>,
    pub events: Arc<dyn Publisher>,
    pub analytics: Arc<dyn Analytics>,
    pub guards: Arc<Guards>,
    pub consumers: Consumers,
    pub exports_repo: Arc<dyn DataExportRepository>,
    pub mail: Arc<TemplatedMailer>,
    pub cache: Arc<dyn Cache>,
    pub public_web_url: String,
}

impl UseCases {
    /// Binds the use cases to their components.
    pub fn new(c: Components) -> Self {
        Self {
            repo: c.repo,
            db: c.db,
            clock: c.clock,
            jobs: c.jobs,
            limiter: c.limiter,
            storage: c.storage,
            events: c.events,
            analytics: c.analytics,
            guards: c.guards,
            consumers: c.consumers,
            exports_repo: c.exports_repo,
            mail: c.mail,
            cache: c.cache,
            public_web_url: c.public_web_url,
        }
    }
}

/// Gives the `MemberAuth` extractor the guards of `Deps`.
impl GuardState for UseCases {
    fn guards(&self) -> &Guards {
        &self.guards
    }
}
