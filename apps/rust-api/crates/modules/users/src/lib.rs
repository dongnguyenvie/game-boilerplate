//! `rb_mod_users`: the member's own account (`me`, onboarding, locale), the member directory and
//! the [`AuthMembersProvider`] the auth module signs in through;
//! account lifecycle, data export and identities.
//!
//! Layout every module follows:
//! - [`domain`]: entities and rules, no IO.
//! - [`app`]: one use case per file on [`app::UseCases`].
//! - [`infra`]: the sqlx repository.
//! - [`http`]: one file per operation (handler, query / path / body DTOs), plus the router.
//!
//! `UsersModule::new` only wires structs: no query, no dial (the offline build of
//! `rb_bin_cli openapi` calls it).

/// The session types of `Accounts`, re-exported so the adapter in `rb_app` names them.
pub use rb_mod_auth_port::{
    AuthPayload, ClientMeta, DeviceInput, OtpChallenge, ParsedPhone, UserIdentity, UserSession,
    VerifiedIdentity,
};

pub mod app;
pub mod domain;
pub mod http;
pub mod infra;

use std::sync::Arc;

use rb_kernel_platform::{Deps, EventRouter, JobRegistry, Module, ModuleRouter, QueueError};

pub use crate::app::{
    Accounts, AdminDirectoryProvider, AdminListItem, AdminSearch, AppleGrant, AuthMembersProvider,
    ChatsReadsProvider, ConsentCheck, Consumers, MemberMetricsProvider, NotificationsReadsProvider,
    SafetyReadsProvider, SubscriptionsReadsProvider, SupportReadsProvider,
};
use crate::app::{Components, UseCases};
use crate::domain::jobs::{
    BUILD_DATA_EXPORT, BuildDataExportPayload, EXPORT_EXPIRY, EXPORT_RETRY_BACKOFF, EXPORT_TRIES,
    PURGE_ACCOUNT, PURGE_SWEEP, PurgeAccountPayload, RETRY_ATTEMPTS, RETRY_BACKOFF,
    REVOKE_APPLE_GRANT, RevokeAppleGrantPayload,
};
use rb_infra_queue::HandlerOptions;

/// The module name: the tag of its operations and its job lane.
pub const NAME: &str = "users";

/// The users module, built once at boot by `rb_app::modules::users`.
pub struct UsersModule {
    cases: Arc<UseCases>,
}

impl UsersModule {
    /// Wires the repository and the use cases on the shared components and the consumed providers.
    pub fn new(deps: &Deps, consumers: Consumers) -> Self {
        Self {
            cases: Arc::new(UseCases::new(Components {
                repo: Arc::new(infra::PgStore),
                db: deps.db.clone(),
                clock: deps.clock.clone(),
                jobs: deps.jobs.clone(),
                events: deps.events.clone(),
                analytics: deps.analytics.clone(),
                limiter: deps.ratelimit.clone(),
                storage: deps.storage.clone(),
                guards: deps.guards.clone(),
                consumers,
                exports_repo: Arc::new(infra::PgDataExports),
                mail: deps.mail.clone(),
                cache: deps.cache.clone(),
                public_web_url: deps.config.http.public_web_url.clone(),
            })),
        }
    }

    /// The member directory and detail sections of the admin console (adapted by `rb_app`).
    pub fn admin_directory(&self) -> Arc<AdminDirectoryProvider> {
        Arc::new(AdminDirectoryProvider::new(self.cases.clone()))
    }

    /// The member reads for a chats module (none is in this repository).
    pub fn chats_reads(&self) -> Arc<ChatsReadsProvider> {
        Arc::new(ChatsReadsProvider::new(self.cases.clone()))
    }

    /// The member reads for a safety module (none is in this repository).
    pub fn safety_reads(&self) -> Arc<SafetyReadsProvider> {
        Arc::new(SafetyReadsProvider::new(self.cases.clone()))
    }

    /// The member reads for a support module (none is in this repository).
    pub fn support_reads(&self) -> Arc<SupportReadsProvider> {
        Arc::new(SupportReadsProvider::new(self.cases.clone()))
    }

    /// The member reads for a subscriptions module (none is in this repository).
    pub fn subscriptions_reads(&self) -> Arc<SubscriptionsReadsProvider> {
        Arc::new(SubscriptionsReadsProvider::new(self.cases.clone()))
    }

    /// The member reads for a notifications module (none is in this repository).
    pub fn notifications_reads(&self) -> Arc<NotificationsReadsProvider> {
        Arc::new(NotificationsReadsProvider::new(self.cases.clone()))
    }

    /// The provider the auth module consumes through the port crate (`rb_app` adapts it).
    pub fn auth_members(&self) -> Arc<AuthMembersProvider> {
        Arc::new(AuthMembersProvider::new(self.cases.clone()))
    }
}

/// The member counts of the dashboard metrics; it needs `Deps` only, so the admin adapter builds
/// it without a cycle.
pub fn member_metrics(deps: &Deps) -> Arc<MemberMetricsProvider> {
    Arc::new(MemberMetricsProvider::new(deps.db.clone()))
}

impl Module for UsersModule {
    fn name(&self) -> &'static str {
        NAME
    }

    fn mail_templates(&self) -> &'static [&'static str] {
        &["data-export-ready", "email-changed-notice"]
    }

    fn router(&self) -> ModuleRouter {
        http::router(self.cases.clone())
    }

    fn jobs(&self, jobs: &mut JobRegistry, _outbox: &dyn EventRouter) -> Result<(), QueueError> {
        {
            let cases = self.cases.clone();
            jobs.register_typed(
                PURGE_ACCOUNT,
                HandlerOptions::default()
                    .attempts(RETRY_ATTEMPTS)
                    .backoff(RETRY_BACKOFF),
                move |payload: PurgeAccountPayload, _job| {
                    let cases = cases.clone();
                    async move { cases.run_purge_account(payload).await }
                },
            )?;
        }
        {
            let cases = self.cases.clone();
            jobs.register_typed(
                PURGE_SWEEP,
                HandlerOptions::default(),
                move |_payload: serde_json::Value, _job| {
                    let cases = cases.clone();
                    async move { cases.run_purge_sweep().await }
                },
            )?;
            jobs.schedule(
                "users.purge-sweep",
                "0 * * * *",
                PURGE_SWEEP,
                &serde_json::Value::Null,
            )?;
        }
        {
            let cases = self.cases.clone();
            jobs.register_typed(
                REVOKE_APPLE_GRANT,
                HandlerOptions::default()
                    .attempts(RETRY_ATTEMPTS)
                    .backoff(RETRY_BACKOFF),
                move |payload: RevokeAppleGrantPayload, _job| {
                    let cases = cases.clone();
                    async move { cases.run_revoke_apple_grant(payload).await }
                },
            )?;
        }
        {
            let cases = self.cases.clone();
            jobs.register_typed(
                BUILD_DATA_EXPORT,
                HandlerOptions::default()
                    .attempts(EXPORT_TRIES)
                    .backoff(EXPORT_RETRY_BACKOFF),
                move |payload: BuildDataExportPayload, job| {
                    let cases = cases.clone();
                    async move { cases.run_build_data_export(payload, job.attempt).await }
                },
            )?;
        }
        {
            let cases = self.cases.clone();
            jobs.register_typed(
                EXPORT_EXPIRY,
                HandlerOptions::default(),
                move |_payload: serde_json::Value, _job| {
                    let cases = cases.clone();
                    async move { cases.run_export_expiry().await }
                },
            )?;
            jobs.schedule(
                "users.export-expiry",
                "0 * * * *",
                EXPORT_EXPIRY,
                &serde_json::Value::Null,
            )?;
        }
        // gen:jobs
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;

    #[tokio::test]
    async fn router_operations() {
        let h = Harness::new();
        let api = crate::http::router(h.cases.clone()).into_openapi();
        let mut got = Vec::new();
        for (path, item) in &api.paths.paths {
            for op in [&item.get, &item.post, &item.put, &item.patch, &item.delete]
                .into_iter()
                .flatten()
            {
                assert_eq!(
                    op.tags.as_deref(),
                    Some(&["users".to_owned()][..]),
                    "{path}"
                );
                got.push(op.operation_id.clone().unwrap());
            }
        }
        got.sort();
        let mut want = [
            "completeOnboarding",
            "confirmEmailChange",
            "confirmPhoneChange",
            "deleteAccount",
            "downloadDataExport",
            "linkAppleIdentity",
            "linkFacebookIdentity",
            "linkGoogleIdentity",
            "me",
            "member",
            "members",
            "myDataExport",
            "myIdentities",
            "requestDataExport",
            "requestEmailChange",
            "requestPhoneChange",
            "restoreAccount",
            "unlinkIdentity",
            "updateLocale",
            "updateOnboarding",
        ];
        want.sort_unstable();
        assert_eq!(got, want);
    }
}
