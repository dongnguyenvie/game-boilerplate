//! `rb_mod_auth`: sessions (issue, refresh, list, revoke, sign out), consent to the legal
//! documents, the member token validator every `MemberAuth` runs, and the auth events,
//! plus email, phone OTP and provider sign-in.
//!
//! Layout every module follows:
//! - [`domain`]: entities and rules, no IO.
//! - [`app`]: one use case per file on [`app::UseCases`].
//! - [`infra`]: the sqlx repository.
//! - [`http`]: one file per operation (handler, query / path / body DTOs), plus the router.
//!
//! `AuthModule::new` only wires structs: no query, no dial (the offline build of
//! `rb_bin_cli openapi` calls it).

pub mod app;
pub mod domain;
pub mod http;
pub mod infra;

use std::sync::Arc;

use rb_kernel_http::AlreadyBound;
use rb_kernel_platform::{Deps, EventRouter, JobRegistry, Module, ModuleRouter, QueueError};

pub use crate::app::{
    AccountsProvider, ConsentProvider, Consumers, Legal, LegalVersions, MemberTokenValidator,
    Members, PlatformReadsProvider, SubscriptionsReadsProvider,
};
use crate::app::{Components, Settings, UseCases};
use crate::domain::jobs::{OTP_MAIL, OtpMailPayload};
/// The session platform reads alone, without the members or the guards: what the admin dashboard
/// consumes (`adapters/admin_metrics.rs`).
pub fn platform_reads(deps: &Deps) -> Arc<PlatformReadsProvider> {
    Arc::new(PlatformReadsProvider::new(deps.db.clone()))
}

/// The DTOs and topics of the module, for `rb_app` adapters.
pub use rb_mod_auth_port as port;
/// The member shape of [`Members`], from the users port.
pub use rb_mod_users_port::{AuthMember, CreateAuthMemberError};

/// The module name: the tag of its operations and its job lane.
pub const NAME: &str = "auth";

/// The consent check alone, without the members or the guards: what the users module consumes
/// (`adapters/users_auth.rs`), so building it never builds the auth module.
pub fn consent_provider(deps: &Deps, legal: Arc<dyn Legal>) -> Arc<ConsentProvider> {
    Arc::new(ConsentProvider::new(
        Arc::new(infra::PgStore),
        deps.db.clone(),
        deps.cache.clone(),
        legal,
    ))
}

/// The identity providers from `config.auth`.
fn idp(deps: &Deps) -> app::Idp {
    use app::{IdpSettings, non_empty_ids};
    use infra::idp::{AppleKey, AppleSignIn, IdpEndpoints, Verifier};
    let a = &deps.config.auth;
    let secret = |s: &Option<rb_kernel_config::Secret<String>>| {
        s.as_ref().map(|v| v.expose().clone()).unwrap_or_default()
    };
    let d = IdpEndpoints::default();
    let pick = |o: &Option<String>, d: String| o.clone().filter(|s| !s.is_empty()).unwrap_or(d);
    let ends = IdpEndpoints {
        google_certs_url: pick(&a.idp_google_certs_url, d.google_certs_url),
        apple_base: pick(&a.idp_apple_base, d.apple_base),
        facebook_base: pick(&a.idp_facebook_base, d.facebook_base),
        graph_base: pick(&a.idp_graph_base, d.graph_base),
    };
    app::Idp {
        settings: IdpSettings {
            google_client_ids: non_empty_ids([
                a.google_client_id_ios.as_deref(),
                a.google_client_id_android.as_deref(),
                a.google_client_id_web.as_deref(),
            ]),
            apple_audiences: non_empty_ids([
                a.apple_bundle_id.as_deref(),
                a.apple_services_id.as_deref(),
            ]),
            facebook_app_id: a.facebook_app_id.clone().unwrap_or_default(),
            facebook_secret: secret(&a.facebook_app_secret),
        },
        verifier: Arc::new(Verifier::with_endpoints(&ends)),
        grants: Arc::new(AppleSignIn::with_base(
            AppleKey {
                team_id: a.apple_team_id.clone().unwrap_or_default(),
                key_id: a.apple_key_id.clone().unwrap_or_default(),
                private_key: secret(&a.apple_private_key),
            },
            deps.cipher.clone(),
            ends.apple_base.clone(),
        )),
    }
}

/// The use cases of the auth module, without binding the member validator into the guards.
fn build_cases(deps: &Deps, consumers: Consumers) -> Arc<UseCases> {
    let auth = &deps.config.auth;
    Arc::new(UseCases::new(Components {
        repo: Arc::new(infra::PgStore),
        db: deps.db.clone(),
        clock: deps.clock.clone(),
        cache: deps.cache.clone(),
        events: deps.events.clone(),
        limiter: deps.ratelimit.clone(),
        tokens: deps.tokens.clone(),
        guards: deps.guards.clone(),
        mail: deps.mail.clone(),
        jobs: deps.jobs.clone(),
        sms: deps.sms.clone(),
        analytics: deps.analytics.clone(),
        settings: Settings {
            access_ttl: auth.access_ttl,
            refresh_ttl: auth.refresh_ttl,
            max_sessions: auth.max_sessions,
            otp_secret: auth
                .otp_secret
                .as_ref()
                .map(|s| s.expose().clone())
                .unwrap_or_default(),
            allowed_countries: deps.config.sms.allowed_countries.clone(),
            email_bypass: auth.email_bypass,
        },
        consents: consent_provider(deps, consumers.legal.clone()),
        consumers,
        idp: idp(deps),
        grant_store: Arc::new(infra::PgStore),
    }))
}

/// The accounts provider alone, like [`consent_provider`]: one build of the use cases, and the
/// member validator is not bound (only [`AuthModule::new`] binds it), so the users and moderation
/// adapters never build a second auth module.
pub fn accounts_provider(deps: &Deps, consumers: Consumers) -> Arc<AccountsProvider> {
    Arc::new(AccountsProvider::new(build_cases(deps, consumers)))
}

/// The auth module, built once at boot by `rb_app::modules::auth`.
pub struct AuthModule {
    cases: Arc<UseCases>,
}

impl AuthModule {
    /// Wires the repository and the use cases and binds the member validator into the shared
    /// guards. Built once per process: a second build is a boot error.
    pub fn new(deps: &Deps, consumers: Consumers) -> Result<Self, AlreadyBound> {
        let cases = build_cases(deps, consumers);
        if deps.config.auth.email_bypass {
            tracing::warn!(
                "AUTH_EMAIL_BYPASS=true: POST /v1/auth/email-bypass signs anyone in as any email without a code (temporary; remove before real users)"
            );
        }
        deps.guards
            .bind_member(Arc::new(MemberTokenValidator::new(cases.clone())))?;
        Ok(Self { cases })
    }

    /// The provider the users module consumes.
    pub fn accounts(&self) -> Arc<AccountsProvider> {
        Arc::new(AccountsProvider::new(self.cases.clone()))
    }

    /// The provider for a subscriptions module (none is in this repository).
    pub fn subscriptions_reads(&self) -> Arc<SubscriptionsReadsProvider> {
        Arc::new(SubscriptionsReadsProvider::new(self.cases.clone()))
    }
}

impl Module for AuthModule {
    fn name(&self) -> &'static str {
        NAME
    }

    fn mail_templates(&self) -> &'static [&'static str] {
        &["otp-code"]
    }

    fn router(&self) -> ModuleRouter {
        http::router(self.cases.clone())
    }

    fn jobs(&self, jobs: &mut JobRegistry, _outbox: &dyn EventRouter) -> Result<(), QueueError> {
        {
            let cases = self.cases.clone();
            jobs.register_typed(
                OTP_MAIL,
                app::otp_mail_options(),
                move |payload: OtpMailPayload, _job| {
                    let cases = cases.clone();
                    async move { cases.run_otp_mail(payload).await }
                },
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
        let api = crate::http::router(Harness::new().cases.clone()).into_openapi();
        let mut ops = vec![];
        for (path, item) in &api.paths.paths {
            for (_, op) in [
                ("get", &item.get),
                ("post", &item.post),
                ("put", &item.put),
                ("delete", &item.delete),
                ("patch", &item.patch),
            ] {
                if let Some(op) = op {
                    assert_eq!(op.tags.as_deref(), Some(&["auth".to_owned()][..]), "{path}");
                    ops.push(op.operation_id.clone().unwrap_or_default());
                }
            }
        }
        ops.sort();
        let want = [
            "acceptConsent",
            "mySessions",
            "phoneCountries",
            "refreshSession",
            "requestEmailOtp",
            "requestPhoneOtp",
            "revokeSession",
            "signInWithApple",
            "signInWithFacebook",
            "signInWithGoogle",
            "signOut",
            "signOutEverywhere",
            "verifyEmailOtp",
            "verifyPhoneOtp",
        ];
        assert_eq!(ops.len(), want.len(), "{ops:?}");
        for w in want {
            assert!(ops.iter().any(|o| o == w), "{w} in {ops:?}");
        }
    }
}
