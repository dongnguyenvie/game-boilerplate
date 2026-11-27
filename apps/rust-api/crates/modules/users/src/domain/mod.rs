//! Entities and rules of the users module (no IO).

mod errors;
mod first_name;
pub mod jobs;
pub mod registry;
mod user;

pub use errors::{
    account_banned, account_suspended, identity_in_use, invalid_email, invalid_first_name,
    last_identity, not_found, onboarding_incomplete_consent, onboarding_incomplete_step,
    otp_expired, restore_unavailable,
};
pub use first_name::clean_first_name;
pub use user::{OnboardingStatus, User, contact_email, onboarding_status};

/// The first name length limit, in characters after trimming.
pub const FIRST_NAME_MAX: usize = 30;

/// How long a deleted account can be restored before the purge removes it.
pub const DELETION_GRACE_DAYS: i64 = 30;

/// The longest deletion reason, in characters.
pub const DELETION_REASON_MAX: usize = 500;

/// The email of a purged tombstone.
pub fn purged_email(user_id: &str) -> String {
    format!("deleted+{user_id}@purged.invalid")
}

/// The most bytes of a user agent a session row keeps.
pub const USER_AGENT_MAX: usize = 300;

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

/// How long a pending change of email or phone lasts, the OTP TTL.
pub const CONTACT_CHANGE_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The `users.email` of a member without an email identity.
pub fn phone_user_email(user_id: &str) -> String {
    format!("phone-{user_id}@phone.invalid")
}

/// A placeholder address: never mailed, never an identity value.
pub fn is_placeholder_email(email: &str) -> bool {
    email.ends_with(".invalid")
}

/// The ban-list form of an address: lower case, no `+tag`, no dots for Gmail.
pub fn canonical_email(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let (local, domain) = lower.split_once('@').unwrap_or((lower.as_str(), ""));
    let mut name = local.split('+').next().unwrap_or("").to_owned();
    let mut domain = domain.to_owned();
    if domain == "gmail.com" || domain == "googlemail.com" {
        domain = "gmail.com".to_owned();
        name = name.replace('.', "");
    }
    format!("{name}@{domain}")
}

/// The member's contact address from their identities: the email identity first, then
/// Google, Apple, Facebook; empty when none carries one.
pub fn contact_email_of(identities: &[rb_mod_auth_port::UserIdentity]) -> String {
    for provider in ["EMAIL", "GOOGLE", "APPLE", "FACEBOOK"] {
        for i in identities {
            if i.provider == provider
                && let Some(e) = i.email.as_deref()
                && !e.is_empty()
            {
                return e.to_owned();
            }
        }
    }
    String::new()
}
