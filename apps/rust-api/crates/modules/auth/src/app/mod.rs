//! The use cases of the auth module, one per file. [`UseCases`] holds what they share and each use
//! case is one method in its own file; the traits they need are declared in [`ports`], so a use
//! case never sees sqlx.

mod accept_consent;
mod accounts;
mod apple_grants;
mod consents;
mod identity_tokens;
mod my_sessions;
mod otp;
mod otp_mail_job;
mod phone_countries;
mod platform_reads;
mod ports;
mod publish_signed_out;
mod publish_signed_out_everywhere;
mod publish_signed_up;
mod refresh_session;
mod request_email_otp;
mod request_phone_otp;
mod revoke_session;
mod send_phone_changed_notice;
mod session_issuer;
mod sign_in;
mod sign_in_with_apple;
mod sign_in_with_email_bypass;
mod sign_in_with_facebook;
mod sign_in_with_google;
mod sign_out;
mod sign_out_everywhere;
mod subscriptions_reads;
#[cfg(test)]
pub(crate) mod testing;
mod validator;
mod verify_email_otp;
mod verify_phone_otp;

pub use accounts::AccountsProvider;
pub use apple_grants::AppleGrantStore;
pub use consents::ConsentProvider;
pub use identity_tokens::{
    AppleGrants, IdentityVerifier, Idp, IdpError, IdpSettings, non_empty_ids,
};
pub use my_sessions::MemberSession;
pub(crate) use otp_mail_job::otp_mail_options;
pub use phone_countries::PhoneCountry;
pub use platform_reads::PlatformReadsProvider;
pub use ports::{Consumers, Legal, LegalVersions, Members, Repository};
pub use sign_in::SignInContext;
pub use sign_in_with_apple::AppleSignIn;
pub use subscriptions_reads::SubscriptionsReadsProvider;
pub use validator::MemberTokenValidator;

use std::sync::Arc;
use std::time::Duration;

use rb_infra_cache::Cache;
use rb_infra_events::Publisher;
use rb_infra_mailer::TemplatedMailer;
use rb_infra_observability::Analytics;
use rb_infra_queue::Queue;
use rb_infra_ratelimit::Limiter;
use rb_infra_security::TokenProvider;
use rb_infra_sms::Sender as SmsSender;
use rb_kernel_core::Clock;
use rb_kernel_db::Db;
use rb_kernel_http::{GuardState, Guards};

/// The session lifetimes and cap, the OTP secret and the SMS countries, from `config`.
#[derive(Clone)]
pub struct Settings {
    pub access_ttl: Duration,
    pub refresh_ttl: Duration,
    pub max_sessions: u32,
    /// `AUTH_OTP_SECRET`: the HMAC key of OTP codes; empty refuses every code.
    pub otp_secret: String,
    /// `SMS_ALLOWED_COUNTRIES`, ISO 3166-1 alpha-2; empty means `VN`.
    pub allowed_countries: Vec<String>,
    /// `AUTH_EMAIL_BYPASS`: TEMPORARY sign-in by email alone, no code (`signInWithEmailBypass`).
    pub email_bypass: bool,
}

/// What `UseCases::new` takes.
pub struct Components {
    pub repo: Arc<dyn Repository>,
    pub db: Db,
    pub clock: Arc<dyn Clock>,
    pub cache: Arc<dyn Cache>,
    pub events: Arc<dyn Publisher>,
    pub limiter: Arc<dyn Limiter>,
    pub tokens: Arc<dyn TokenProvider>,
    pub guards: Arc<Guards>,
    pub mail: Arc<TemplatedMailer>,
    /// Enqueues the code mails (`auth.otp-mail`).
    pub jobs: Arc<dyn Queue>,
    pub sms: Arc<dyn SmsSender>,
    pub analytics: Arc<dyn Analytics>,
    pub settings: Settings,
    pub consents: Arc<ConsentProvider>,
    pub consumers: Consumers,
    /// The identity providers.
    pub idp: Idp,
    pub grant_store: Arc<dyn AppleGrantStore>,
}

/// The use cases of the module on their shared components.
pub struct UseCases {
    repo: Arc<dyn Repository>,
    db: Db,
    clock: Arc<dyn Clock>,
    cache: Arc<dyn Cache>,
    events: Arc<dyn Publisher>,
    limiter: Arc<dyn Limiter>,
    tokens: Arc<dyn TokenProvider>,
    guards: Arc<Guards>,
    mail: Arc<TemplatedMailer>,
    jobs: Arc<dyn Queue>,
    sms: Arc<dyn SmsSender>,
    analytics: Arc<dyn Analytics>,
    settings: Settings,
    consents: Arc<ConsentProvider>,
    members: Arc<dyn Members>,
    idp: Idp,
    grant_store: Arc<dyn AppleGrantStore>,
}

impl UseCases {
    /// Binds the use cases to their components.
    pub fn new(c: Components) -> Self {
        Self {
            repo: c.repo,
            db: c.db,
            clock: c.clock,
            cache: c.cache,
            events: c.events,
            limiter: c.limiter,
            tokens: c.tokens,
            guards: c.guards,
            mail: c.mail,
            jobs: c.jobs,
            sms: c.sms,
            analytics: c.analytics,
            settings: c.settings,
            consents: c.consents,
            members: c.consumers.members,
            idp: c.idp,
            grant_store: c.grant_store,
        }
    }

    /// The consent guard of member operations.
    pub async fn require_consent(&self, user_id: &str) -> Result<(), rb_kernel_core::AppError> {
        self.consents.require(user_id).await
    }
}

impl GuardState for UseCases {
    fn guards(&self) -> &Guards {
        &self.guards
    }
}
