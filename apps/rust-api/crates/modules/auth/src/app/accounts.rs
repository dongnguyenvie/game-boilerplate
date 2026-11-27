//! The provider the users module consumes: start a session, revoke every session, the consent
//! check, the restore token and the codes of the contact change flows.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::Locale;
use rb_kernel_db::{Conn, ConstraintKind};
use rb_mod_auth_port::{
    AuthPayload, ClientMeta, DeviceInput, OtpChallenge, ParsedPhone, UserIdentity, UserSession,
};

use super::UseCases;
use crate::domain::{
    Identity, RESTORE_TOKEN_TTL, identity_in_use, new_opaque_token, restore_burn_key, restore_key,
    session_revoked, to_auth_user,
};

/// Sessions and consent for the users module.
pub struct AccountsProvider {
    pub(super) cases: Arc<UseCases>,
}

impl AccountsProvider {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }

    /// Whether the member holds the current Terms and Privacy.
    pub async fn has_current_consent(&self, user_id: &str) -> Result<bool, AppError> {
        self.cases.consents.has(user_id).await
    }

    /// Opens a session for a member (restore after deletion).
    pub async fn start_session(
        &self,
        user_id: &str,
        device: &DeviceInput,
        meta: &ClientMeta,
    ) -> Result<AuthPayload, AppError> {
        let c = &self.cases;
        let Some(member) = c.members.find(c.db.conn(), user_id).await? else {
            return Err(session_revoked());
        };
        let mut tx = c.db.begin().await?;
        let issued = c.create_session(&mut tx, user_id, device, meta).await?;
        tx.commit().await?;
        let has = c.consents.has(user_id).await?;
        Ok(AuthPayload {
            access_token: issued.access.value,
            refresh_token: issued.refresh_token,
            access_token_expires_at: issued.access.expires_at,
            user: to_auth_user(&member),
            is_new_user: false,
            needs_consent: !has,
        })
    }

    /// Ends every session of the member and drops the cached checks.
    pub async fn revoke_all_sessions(&self, user_id: &str) -> Result<(), AppError> {
        self.cases.revoke_all_sessions(user_id).await
    }

    /// Issues a single-use restore token for the member, valid [`RESTORE_TOKEN_TTL`]; the
    /// sign-in refusals hand it out.
    pub async fn issue_restore_token(&self, user_id: &str) -> Result<String, AppError> {
        let token = new_opaque_token();
        self.cases
            .cache
            .set(&restore_key(&token), user_id.as_bytes(), RESTORE_TOKEN_TTL)
            .await
            .map_err(AppError::internal)?;
        Ok(token)
    }

    /// The member id of a restore token, burning it; `None` when unknown, expired or used.
    pub async fn redeem_restore_token(&self, token: &str) -> Result<Option<String>, AppError> {
        let cache = &self.cases.cache;
        let Some(raw) = cache
            .get(&restore_key(token))
            .await
            .map_err(AppError::internal)?
        else {
            return Ok(None);
        };
        let n = cache
            .incr(&restore_burn_key(token), RESTORE_TOKEN_TTL)
            .await
            .map_err(AppError::internal)?;
        if n != 1 {
            return Ok(None);
        }
        cache
            .delete(&[restore_key(token).as_str()])
            .await
            .map_err(AppError::internal)?;
        Ok(Some(String::from_utf8_lossy(&raw).into_owned()))
    }

    /// Mails a code to an address (the email change flow).
    pub async fn request_email_otp(
        &self,
        email: &str,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError> {
        self.cases.request_email_otp(email, locale, ip).await
    }

    /// The verified email of an email challenge, burning it.
    pub async fn verify_email_otp(
        &self,
        challenge_id: &str,
        code: &str,
    ) -> Result<String, AppError> {
        self.cases.verify_email_code(challenge_id, code).await
    }

    /// Parses a typed number.
    pub fn parse_phone(&self, raw: &str, country: &str) -> Result<ParsedPhone, AppError> {
        self.cases.parse_phone(raw, country)
    }

    /// Texts a code to a parsed number (the phone change flow).
    pub async fn request_phone_otp(
        &self,
        phone: &ParsedPhone,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError> {
        self.cases.request_phone_otp(phone, locale, ip).await
    }

    /// The verified E.164 number of a phone challenge, burning it.
    pub async fn verify_phone_otp(
        &self,
        challenge_id: &str,
        code: &str,
    ) -> Result<String, AppError> {
        self.cases.verify_phone_code(challenge_id, code).await
    }

    /// Texts the old number that the account moved; best effort.
    pub async fn send_phone_changed_notice(
        &self,
        previous_e164: &str,
        new_e164: &str,
        locale: Locale,
    ) {
        self.cases
            .send_phone_changed_notice(previous_e164, new_e164, locale)
            .await;
    }
}

fn user_identity(i: Identity) -> UserIdentity {
    UserIdentity {
        id: i.id,
        user_id: i.user_id,
        provider: i.provider,
        provider_user_id: i.provider_user_id,
        email: i.email,
        email_verified: i.email_verified,
        refresh_token_enc: i.refresh_token_enc,
        client_id: i.client_id,
        created_at: i.created_at,
        updated_at: i.updated_at,
    }
}

/// A unique violation of `identities` is the member-facing `IDENTITY_IN_USE`; calls join the
/// transaction `conn` belongs to.
fn conflict(e: rb_kernel_db::DbError) -> AppError {
    if e.constraint_kind() == Some(ConstraintKind::Unique) {
        identity_in_use()
    } else {
        e.into()
    }
}

/// The identity tables the users module reads and writes.
impl AccountsProvider {
    /// The identities of a member, oldest first.
    pub async fn identities(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<UserIdentity>, AppError> {
        let rows = self.cases.repo.list_identities(conn, user_id).await?;
        Ok(rows.into_iter().map(user_identity).collect())
    }

    /// The ids of the members with an identity of this provider subject (admin search).
    pub async fn user_ids_by_subject(
        &self,
        conn: Conn<'_>,
        subject: &str,
    ) -> Result<Vec<String>, AppError> {
        Ok(self.cases.repo.user_ids_by_subject(conn, subject).await?)
    }

    /// The member's live sessions, most recently used first (admin detail).
    pub async fn active_sessions(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<UserSession>, AppError> {
        let rows = self
            .cases
            .repo
            .list_active_sessions(conn, user_id, self.cases.clock.now())
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| UserSession {
                id: r.id,
                device_name: r.device_name,
                platform: r.platform,
                app_version: r.app_version,
                ip: r.ip,
                last_used_at: r.last_used_at,
                created_at: r.created_at,
            })
            .collect())
    }

    /// The identity of a provider subject, or `None`.
    pub async fn identity_by_subject(
        &self,
        conn: Conn<'_>,
        provider: &str,
        subject: &str,
    ) -> Result<Option<UserIdentity>, AppError> {
        let found = self
            .cases
            .repo
            .find_identity(conn, provider, subject)
            .await?;
        Ok(found.map(user_identity))
    }

    /// Adds an identity; `IDENTITY_IN_USE` on a unique violation.
    pub async fn create_identity(&self, conn: Conn<'_>, i: UserIdentity) -> Result<(), AppError> {
        let row = Identity {
            id: i.id,
            user_id: i.user_id,
            provider: i.provider,
            provider_user_id: i.provider_user_id,
            email: i.email,
            email_verified: i.email_verified,
            refresh_token_enc: i.refresh_token_enc,
            client_id: i.client_id,
            created_at: i.created_at,
            updated_at: i.updated_at,
        };
        self.cases
            .repo
            .create_identity(conn, &row)
            .await
            .map_err(conflict)
    }

    /// Serialises identity changes of one member until the transaction ends.
    pub async fn lock_identities(&self, conn: Conn<'_>, user_id: &str) -> Result<(), AppError> {
        Ok(self.cases.repo.lock_identities(conn, user_id).await?)
    }

    /// Removes one identity.
    pub async fn delete_identity(&self, conn: Conn<'_>, id: &str) -> Result<(), AppError> {
        Ok(self.cases.repo.delete_identity(conn, id).await?)
    }

    /// Upserts the EMAIL identity; the previous identity email, empty when none.
    pub async fn set_email_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
        now: DateTime<Utc>,
    ) -> Result<String, AppError> {
        self.cases
            .repo
            .set_email_identity(conn, user_id, email, now)
            .await
            .map_err(conflict)
    }

    /// Upserts the PHONE identity; the previous number, empty when none.
    pub async fn set_phone_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
        now: DateTime<Utc>,
    ) -> Result<String, AppError> {
        self.cases
            .repo
            .set_phone_identity(conn, user_id, phone, now)
            .await
            .map_err(conflict)
    }

    /// Another member's identity holds the address.
    pub async fn email_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
    ) -> Result<bool, AppError> {
        Ok(self.cases.repo.email_taken(conn, user_id, email).await?)
    }

    /// Another member's identity holds the number.
    pub async fn phone_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
    ) -> Result<bool, AppError> {
        Ok(self.cases.repo.phone_taken(conn, user_id, phone).await?)
    }

    /// The stored Apple refresh token and client id of a member.
    pub async fn apple_grant_of(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        Ok(self.cases.repo.apple_grant_of(conn, user_id).await?)
    }

    /// Deletes the sessions, identities and consents of a member (the purge).
    pub async fn purge_member(&self, conn: Conn<'_>, user_id: &str) -> Result<(), AppError> {
        Ok(self.cases.repo.purge_member(conn, user_id).await?)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::{Harness, member, sign_in_ctx};
    use crate::domain::consent_cache_key;
    use chrono::Utc;

    #[tokio::test]
    async fn restore_token_once() {
        let h = Harness::new();
        let a = h.accounts();
        let t = a.issue_restore_token("u1").await.unwrap();
        assert_eq!(
            a.redeem_restore_token(&t).await.unwrap().as_deref(),
            Some("u1")
        );
        assert_eq!(a.redeem_restore_token(&t).await.unwrap(), None);
        assert_eq!(a.redeem_restore_token("unknown").await.unwrap(), None);
    }

    #[tokio::test]
    async fn start_session_rules() {
        let Some(h) = Harness::with_db() else {
            return;
        };
        let a = h.accounts();
        let ctx = sign_in_ctx("d1");
        let e = a
            .start_session("u1", &ctx.device, &ctx.meta)
            .await
            .unwrap_err();
        assert_eq!((e.status(), e.code()), (401, "SESSION_REVOKED"));
        h.members.put(member("u1", "a@x.io", "ACTIVE"));
        let p = a.start_session("u1", &ctx.device, &ctx.meta).await.unwrap();
        assert!(p.needs_consent);
        assert!(!p.is_new_user);
        assert_eq!(p.user.id, "u1");
        assert_eq!(h.repo.sessions.lock().unwrap().len(), 1);
        // with the current pair on record the member needs no consent
        for doc in ["TERMS", "PRIVACY"] {
            let v = if doc == "TERMS" { "t1" } else { "p1" };
            h.repo
                .consents
                .lock()
                .unwrap()
                .push(crate::domain::Consent {
                    id: doc.into(),
                    user_id: "u1".into(),
                    document: doc.into(),
                    version: v.into(),
                    accepted_at: Utc::now(),
                    ip: None,
                    user_agent: None,
                    platform: None,
                    app_version: None,
                    created_at: Utc::now(),
                });
        }
        let _ = consent_cache_key("u1", "t1", "p1");
        let p = a.start_session("u1", &ctx.device, &ctx.meta).await.unwrap();
        assert!(!p.needs_consent);
    }
}
