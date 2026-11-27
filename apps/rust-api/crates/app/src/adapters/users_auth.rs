//! `rb_mod_users` consumes the consent check and the accounts provider from the auth module.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::{FacebookTokenKind, Locale};
use rb_kernel_db::Conn;
use rb_kernel_platform::Deps;
use rb_mod_auth::port::{OtpChallenge, ParsedPhone, UserIdentity, VerifiedIdentity};
use rb_mod_auth::{AccountsProvider, ConsentProvider};
use rb_mod_users::{
    Accounts, AppleGrant, AuthPayload, ClientMeta, ConsentCheck, DeviceInput, UserSession,
};

use super::{AuthAppConfig, AuthUsers};

/// The auth module as the users module consumes it. The consent check is built eagerly on its own
/// (no members, no guards); the accounts provider needs a whole auth module, which needs a users
/// module, which needs this adapter: it is built on the first call so the cycle never closes at
/// boot.
pub struct UsersAuth {
    deps: Deps,
    consents: Arc<ConsentProvider>,
    accounts: OnceLock<Arc<AccountsProvider>>,
}

impl UsersAuth {
    pub fn new(deps: &Deps) -> Self {
        Self {
            deps: deps.clone(),
            consents: rb_mod_auth::consent_provider(deps, Arc::new(AuthAppConfig::new(deps))),
            accounts: OnceLock::new(),
        }
    }

    fn accounts(&self) -> &Arc<AccountsProvider> {
        self.accounts.get_or_init(|| {
            rb_mod_auth::accounts_provider(
                &self.deps,
                rb_mod_auth::Consumers {
                    members: Arc::new(AuthUsers::new(&self.deps)),
                    legal: Arc::new(AuthAppConfig::new(&self.deps)),
                },
            )
        })
    }
}

#[async_trait]
impl ConsentCheck for UsersAuth {
    async fn has_current_consent(&self, user_id: &str) -> Result<bool, AppError> {
        self.consents.has(user_id).await
    }
}

#[async_trait]
impl Accounts for UsersAuth {
    async fn revoke_all_sessions(&self, user_id: &str) -> Result<(), AppError> {
        self.accounts().revoke_all_sessions(user_id).await
    }

    async fn redeem_restore_token(&self, token: &str) -> Result<Option<String>, AppError> {
        self.accounts().redeem_restore_token(token).await
    }

    async fn start_session(
        &self,
        user_id: &str,
        device: &DeviceInput,
        meta: &ClientMeta,
    ) -> Result<AuthPayload, AppError> {
        self.accounts().start_session(user_id, device, meta).await
    }

    async fn apple_grant_of(&self, user_id: &str) -> Result<Option<AppleGrant>, AppError> {
        let g = self
            .accounts()
            .apple_grant_of(self.deps.db.conn(), user_id)
            .await?;
        Ok(g.map(|(refresh_token_enc, client_id)| AppleGrant {
            refresh_token_enc,
            client_id,
        }))
    }

    async fn revoke_apple_grant(
        &self,
        refresh_token_enc: &str,
        client_id: &str,
    ) -> Result<(), AppError> {
        self.accounts()
            .revoke_apple_grant(refresh_token_enc, client_id)
            .await
    }

    async fn purge_member(&self, conn: Conn<'_>, user_id: &str) -> Result<(), AppError> {
        self.accounts().purge_member(conn, user_id).await
    }

    async fn verify_google(&self, id_token: &str) -> Result<VerifiedIdentity, AppError> {
        self.accounts().verify_google(id_token).await
    }

    async fn verify_apple(
        &self,
        identity_token: &str,
        raw_nonce: &str,
    ) -> Result<VerifiedIdentity, AppError> {
        self.accounts()
            .verify_apple(identity_token, raw_nonce)
            .await
    }

    async fn verify_facebook(
        &self,
        token: &str,
        kind: FacebookTokenKind,
        nonce: &str,
    ) -> Result<VerifiedIdentity, AppError> {
        self.accounts().verify_facebook(token, kind, nonce).await
    }

    async fn store_apple_grant(&self, subject: &str, authorization_code: &str, client_id: &str) {
        self.accounts()
            .store_apple_grant(subject, authorization_code, client_id)
            .await;
    }

    async fn request_email_otp(
        &self,
        email: &str,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError> {
        self.accounts().request_email_otp(email, locale, ip).await
    }

    async fn verify_email_otp(&self, challenge_id: &str, code: &str) -> Result<String, AppError> {
        self.accounts().verify_email_otp(challenge_id, code).await
    }

    fn parse_phone(&self, raw: &str, country: &str) -> Result<ParsedPhone, AppError> {
        self.accounts().parse_phone(raw, country)
    }

    async fn request_phone_otp(
        &self,
        phone: &ParsedPhone,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError> {
        self.accounts().request_phone_otp(phone, locale, ip).await
    }

    async fn verify_phone_otp(&self, challenge_id: &str, code: &str) -> Result<String, AppError> {
        self.accounts().verify_phone_otp(challenge_id, code).await
    }

    async fn send_phone_changed_notice(&self, previous_e164: &str, new_e164: &str, locale: Locale) {
        self.accounts()
            .send_phone_changed_notice(previous_e164, new_e164, locale)
            .await;
    }

    async fn identities(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<UserIdentity>, AppError> {
        self.accounts().identities(conn, user_id).await
    }

    async fn user_ids_by_subject(
        &self,
        conn: Conn<'_>,
        subject: &str,
    ) -> Result<Vec<String>, AppError> {
        self.accounts().user_ids_by_subject(conn, subject).await
    }

    async fn active_sessions(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<UserSession>, AppError> {
        self.accounts().active_sessions(conn, user_id).await
    }

    async fn identity_by_subject(
        &self,
        conn: Conn<'_>,
        provider: &str,
        subject: &str,
    ) -> Result<Option<UserIdentity>, AppError> {
        self.accounts()
            .identity_by_subject(conn, provider, subject)
            .await
    }

    async fn create_identity(
        &self,
        conn: Conn<'_>,
        identity: UserIdentity,
    ) -> Result<(), AppError> {
        self.accounts().create_identity(conn, identity).await
    }

    async fn lock_identities(&self, conn: Conn<'_>, user_id: &str) -> Result<(), AppError> {
        self.accounts().lock_identities(conn, user_id).await
    }

    async fn delete_identity(&self, conn: Conn<'_>, id: &str) -> Result<(), AppError> {
        self.accounts().delete_identity(conn, id).await
    }

    async fn set_email_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
        now: DateTime<Utc>,
    ) -> Result<String, AppError> {
        self.accounts()
            .set_email_identity(conn, user_id, email, now)
            .await
    }

    async fn set_phone_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
        now: DateTime<Utc>,
    ) -> Result<String, AppError> {
        self.accounts()
            .set_phone_identity(conn, user_id, phone, now)
            .await
    }

    async fn email_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
    ) -> Result<bool, AppError> {
        self.accounts().email_taken(conn, user_id, email).await
    }

    async fn phone_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
    ) -> Result<bool, AppError> {
        self.accounts().phone_taken(conn, user_id, phone).await
    }
}
