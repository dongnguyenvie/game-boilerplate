//! Entities, constants and rules of the auth module, no IO.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use rb_kernel_core::enums::MemberStatus;
use rb_kernel_core::{AppError, codes};
use rb_mod_auth_port::AuthUser;
use rb_mod_users_port::AuthMember;

mod errors;
pub mod jobs;

pub use errors::*;

/// How long a validated session stays cached.
pub const ACTIVE_CACHE_TTL: Duration = Duration::from_secs(60);
/// How long a held consent stays cached.
pub const CONSENT_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// `last_active_at` is written at most once per window.
pub const LAST_ACTIVE_THROTTLE: Duration = Duration::from_secs(5 * 60);
/// A restore token lives this long.
pub const RESTORE_TOKEN_TTL: Duration = Duration::from_secs(15 * 60);
/// How long a deleted account can be restored.
pub const DELETION_GRACE_DAYS: i64 = 30;
/// `refreshSession` hits per IP and window.
pub const PUBLIC_REFRESH_RATE_LIMIT: u32 = 100;
/// The window of the public rate limits.
pub const PUBLIC_RATE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// A phone-only account has a synthetic email with this suffix; it is never shown.
pub const PHONE_EMAIL_SUFFIX: &str = "@phone.invalid";
/// The stored user agent is truncated to this many characters.
pub const USER_AGENT_MAX: usize = 300;

/// A row of `sessions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub user_id: String,
    pub device_id: String,
    pub device_name: Option<String>,
    pub platform: String,
    pub app_version: Option<String>,
    pub refresh_token_hash: String,
    pub previous_refresh_token_hash: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A row of `consents`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    pub id: String,
    pub user_id: String,
    pub document: String,
    pub version: String,
    pub accepted_at: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub platform: Option<String>,
    pub app_version: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The cache key of a validated session.
pub fn session_cache_key(session_id: &str) -> String {
    format!("auth-session:{session_id}")
}

/// The cache key of a held consent for the current versions.
pub fn consent_cache_key(user_id: &str, terms: &str, privacy: &str) -> String {
    format!("auth-consent:{user_id}:{terms}:{privacy}")
}

/// The cache key of the last-active throttle.
pub fn last_active_key(user_id: &str) -> String {
    format!("last-active:{user_id}")
}

/// The cache key holding the member id of a restore token.
pub fn restore_key(token: &str) -> String {
    format!(
        "account-restore:{}",
        rb_infra_security::sha256_hex(token.as_bytes())
    )
}

/// The cache key that burns a restore token once.
pub fn restore_burn_key(token: &str) -> String {
    format!(
        "account-restore-burn:{}",
        rb_infra_security::sha256_hex(token.as_bytes())
    )
}

/// The hash a refresh token is stored as.
pub fn hash_token(token: &str) -> String {
    rb_infra_security::sha256_hex(token.as_bytes())
}

/// 32 random bytes, base64 URL without padding.
pub fn new_opaque_token() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b[..]);
    URL_SAFE_NO_PAD.encode(b)
}

/// `None` for an empty string.
pub fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

/// The user agent as stored: at most [`USER_AGENT_MAX`] bytes, cut at a character boundary.
pub fn clip_user_agent(ua: &str) -> String {
    if ua.len() <= USER_AGENT_MAX {
        return ua.to_owned();
    }
    let mut end = USER_AGENT_MAX;
    while !ua.is_char_boundary(end) {
        end -= 1;
    }
    ua[..end].to_owned()
}

/// A time in JSON (RFC 3339, UTC, `Z`).
fn wire_time(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

/// Refuses a member who may not sign in: banned, suspended until later (or for good), or deleted.
pub fn assert_sign_in_allowed(m: &AuthMember, now: DateTime<Utc>) -> Result<(), AppError> {
    if m.status == MemberStatus::Banned.as_str() {
        return Err(AppError::forbidden(codes::ACCOUNT_BANNED, "account banned"));
    }
    if m.status == MemberStatus::Suspended.as_str() && m.suspended_until.is_none_or(|u| u > now) {
        return Err(
            AppError::forbidden(codes::ACCOUNT_SUSPENDED, "account suspended")
                .with_extra("until", m.suspended_until.map(wire_time)),
        );
    }
    if m.status == MemberStatus::Deleted.as_str() || m.deleted_at.is_some() {
        let purge_at = m
            .deleted_at
            .map(|d| wire_time(d + TimeDelta::days(DELETION_GRACE_DAYS)));
        return Err(AppError::forbidden(
            codes::ACCOUNT_PENDING_DELETION,
            "account pending deletion",
        )
        .with_extra("purgeAt", purge_at));
    }
    Ok(())
}

/// A status the member token check refuses like a revoked session.
pub fn member_refused(status: &str) -> bool {
    status == MemberStatus::Deleted.as_str()
        || status == MemberStatus::Suspended.as_str()
        || status == MemberStatus::Banned.as_str()
}

/// The member of a session payload: a phone account's synthetic email is hidden.
pub fn to_auth_user(m: &AuthMember) -> AuthUser {
    AuthUser {
        id: m.id.clone(),
        email: (!m.email.ends_with(PHONE_EMAIL_SUFFIX)).then(|| m.email.clone()),
        name: m.name.clone(),
        status: m.status.clone(),
    }
}

/// A row of `identities`: one sign-in method of a member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub id: String,
    pub user_id: String,
    /// An `AuthProvider` string.
    pub provider: String,
    pub provider_user_id: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub refresh_token_enc: Option<String>,
    pub client_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The `users.email` of a member who signed up with a phone number.
pub fn phone_user_email(user_id: &str) -> String {
    format!("phone-{user_id}{PHONE_EMAIL_SUFFIX}")
}

/// The ban-list form of an address: lower case, no `+tag`, Gmail dots dropped.
pub fn canonical_email(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let (local, domain) = lower.split_once('@').unwrap_or((lower.as_str(), ""));
    let mut name = local.split_once('+').map_or(local, |(n, _)| n).to_owned();
    let mut domain = domain.to_owned();
    if domain == "gmail.com" || domain == "googlemail.com" {
        domain = "gmail.com".to_owned();
        name = name.replace('.', "");
    }
    format!("{name}@{domain}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn member(status: &str) -> AuthMember {
        let now = Utc::now();
        AuthMember {
            id: "u1".into(),
            email: "a@b.co".into(),
            phone: None,
            name: Some("Ann".into()),
            status: status.into(),
            suspended_until: None,
            deleted_at: None,
            purge_after: None,
            purged_at: None,
            onboarding_completed_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn sign_in_rules() {
        let now = Utc::now();
        assert!(assert_sign_in_allowed(&member("ACTIVE"), now).is_ok());
        assert!(assert_sign_in_allowed(&member("ONBOARDING"), now).is_ok());

        let e = assert_sign_in_allowed(&member("BANNED"), now).unwrap_err();
        assert_eq!((e.status(), e.code()), (403, codes::ACCOUNT_BANNED));

        // suspended for good: no `until`
        let e = assert_sign_in_allowed(&member("SUSPENDED"), now).unwrap_err();
        assert_eq!(e.code(), codes::ACCOUNT_SUSPENDED);
        assert_eq!(e.extra().get("until"), Some(&serde_json::Value::Null));

        // suspended until later: refused with `until`
        let mut m = member("SUSPENDED");
        m.suspended_until = Some(now + TimeDelta::hours(2));
        let e = assert_sign_in_allowed(&m, now).unwrap_err();
        assert_eq!(e.code(), codes::ACCOUNT_SUSPENDED);
        assert_eq!(
            e.extra().get("until").and_then(|v| v.as_str()),
            Some(wire_time(m.suspended_until.unwrap()).as_str())
        );
        // the suspension is over
        m.suspended_until = Some(now - TimeDelta::minutes(1));
        assert!(assert_sign_in_allowed(&m, now).is_ok());

        // deleted: purgeAt is deleted_at + 30 days
        let mut m = member("DELETED");
        m.deleted_at = Some(now);
        let e = assert_sign_in_allowed(&m, now).unwrap_err();
        assert_eq!(e.code(), codes::ACCOUNT_PENDING_DELETION);
        assert_eq!(
            e.extra().get("purgeAt").and_then(|v| v.as_str()),
            Some(wire_time(now + TimeDelta::days(DELETION_GRACE_DAYS)).as_str())
        );
        // deleted_at set with another status is deleted too
        let mut m = member("ACTIVE");
        m.deleted_at = Some(now);
        assert!(assert_sign_in_allowed(&m, now).is_err());
    }

    #[test]
    fn auth_user_email() {
        assert_eq!(
            to_auth_user(&member("ACTIVE")).email.as_deref(),
            Some("a@b.co")
        );
        let mut m = member("ACTIVE");
        m.email = phone_user_email("u1");
        assert_eq!(m.email, "phone-u1@phone.invalid");
        let u = to_auth_user(&m);
        assert_eq!(u.email, None);
        assert_eq!((u.id.as_str(), u.name.as_deref()), ("u1", Some("Ann")));
    }

    #[test]
    fn canonical_email_rules() {
        assert_eq!(canonical_email("  Ann@Example.COM "), "ann@example.com");
        assert_eq!(canonical_email("ann+promo@example.com"), "ann@example.com");
        // dots are kept off Gmail
        assert_eq!(canonical_email("a.n.n@example.com"), "a.n.n@example.com");
        assert_eq!(canonical_email("A.n.N+x@Gmail.com"), "ann@gmail.com");
        assert_eq!(canonical_email("a.nn@googlemail.com"), "ann@gmail.com");
    }
}
