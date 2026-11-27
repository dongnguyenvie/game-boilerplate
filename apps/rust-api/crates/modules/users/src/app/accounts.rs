//! What the users module needs from the auth module: sessions, restore token and the Apple grant.
//! `rb_app` adapts the provider of `rb_mod_auth` to it in
//! `adapters/users_auth.rs`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::{FacebookTokenKind, Locale};
use rb_kernel_db::Conn;
use rb_mod_auth_port::{
    AuthPayload, ClientMeta, DeviceInput, OtpChallenge, ParsedPhone, UserIdentity, UserSession,
    VerifiedIdentity,
};

/// The Apple grant of a member, kept encrypted so the purge can give it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleGrant {
    pub refresh_token_enc: String,
    pub client_id: String,
}

/// The auth module as the users module consumes it.
#[async_trait]
pub trait Accounts: Send + Sync {
    /// Ends every session of the member and drops the cached checks.
    async fn revoke_all_sessions(&self, user_id: &str) -> Result<(), AppError>;

    /// The member id of a restore token, burning it; `None` when unknown, expired or used.
    async fn redeem_restore_token(&self, token: &str) -> Result<Option<String>, AppError>;

    /// Opens a session for the member (restore after deletion).
    async fn start_session(
        &self,
        user_id: &str,
        device: &DeviceInput,
        meta: &ClientMeta,
    ) -> Result<AuthPayload, AppError>;

    /// The member's Apple grant, when they signed in with Apple.
    async fn apple_grant_of(&self, user_id: &str) -> Result<Option<AppleGrant>, AppError>;

    /// Gives a grant back to Apple.
    async fn revoke_apple_grant(
        &self,
        refresh_token_enc: &str,
        client_id: &str,
    ) -> Result<(), AppError>;

    /// Deletes the member's identities, sessions and consents on `conn` (the purge).
    async fn purge_member(&self, conn: Conn<'_>, user_id: &str) -> Result<(), AppError>;

    /// A Google ID token.
    async fn verify_google(&self, id_token: &str) -> Result<VerifiedIdentity, AppError>;

    /// An Apple identity token and its raw nonce.
    async fn verify_apple(
        &self,
        identity_token: &str,
        raw_nonce: &str,
    ) -> Result<VerifiedIdentity, AppError>;

    /// A Facebook token of either kind.
    async fn verify_facebook(
        &self,
        token: &str,
        kind: FacebookTokenKind,
        nonce: &str,
    ) -> Result<VerifiedIdentity, AppError>;

    /// Exchanges an Apple authorization code and stores the grant; best effort.
    async fn store_apple_grant(&self, subject: &str, authorization_code: &str, client_id: &str);

    /// Mails a code to an address.
    async fn request_email_otp(
        &self,
        email: &str,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError>;

    /// The verified address of an email challenge, burning it.
    async fn verify_email_otp(&self, challenge_id: &str, code: &str) -> Result<String, AppError>;

    /// Parses a typed number.
    fn parse_phone(&self, raw: &str, country: &str) -> Result<ParsedPhone, AppError>;

    /// Texts a code to a parsed number.
    async fn request_phone_otp(
        &self,
        phone: &ParsedPhone,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError>;

    /// The verified E.164 number of a phone challenge, burning it.
    async fn verify_phone_otp(&self, challenge_id: &str, code: &str) -> Result<String, AppError>;

    /// Texts the old number that the account moved; best effort.
    async fn send_phone_changed_notice(&self, previous_e164: &str, new_e164: &str, locale: Locale);

    /// The identities of a member, oldest first.
    async fn identities(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<UserIdentity>, AppError>;

    /// The ids of the members with an identity of this provider subject (admin search).
    async fn user_ids_by_subject(
        &self,
        conn: Conn<'_>,
        subject: &str,
    ) -> Result<Vec<String>, AppError>;

    /// The member's live sessions, most recently used first (admin detail).
    async fn active_sessions(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<UserSession>, AppError>;

    /// The identity of a provider subject, or `None`.
    async fn identity_by_subject(
        &self,
        conn: Conn<'_>,
        provider: &str,
        subject: &str,
    ) -> Result<Option<UserIdentity>, AppError>;

    /// Adds an identity; `IDENTITY_IN_USE` on a unique violation.
    async fn create_identity(&self, conn: Conn<'_>, identity: UserIdentity)
    -> Result<(), AppError>;

    /// Serialises identity changes of one member until the transaction ends.
    async fn lock_identities(&self, conn: Conn<'_>, user_id: &str) -> Result<(), AppError>;

    /// Removes one identity.
    async fn delete_identity(&self, conn: Conn<'_>, id: &str) -> Result<(), AppError>;

    /// Upserts the EMAIL identity; the previous identity email, empty when none.
    async fn set_email_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
        now: DateTime<Utc>,
    ) -> Result<String, AppError>;

    /// Upserts the PHONE identity; the previous number, empty when none.
    async fn set_phone_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
        now: DateTime<Utc>,
    ) -> Result<String, AppError>;

    /// Another member's identity holds the address.
    async fn email_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
    ) -> Result<bool, AppError>;

    /// Another member's identity holds the number.
    async fn phone_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
    ) -> Result<bool, AppError>;
}
