//! The errors of the admin module.
//!
//! The admin codes are not in `rb_kernel_core::codes` yet; they are declared here with their exact
//! strings and move there when the kernel lists them.

use chrono::{DateTime, SecondsFormat, Utc};
use rb_kernel_core::{AppError, FieldError, codes};

pub const INVALID_CREDENTIALS: &str = "INVALID_CREDENTIALS";
pub const INVALID_TOTP: &str = "INVALID_TOTP";
pub const CHALLENGE_EXPIRED: &str = "CHALLENGE_EXPIRED";
pub const TOTP_ALREADY_ENROLLED: &str = "TOTP_ALREADY_ENROLLED";
pub const WEAK_PASSWORD: &str = "WEAK_PASSWORD";
pub const PASSWORD_CHANGE_REQUIRED: &str = "PASSWORD_CHANGE_REQUIRED";
pub const ADMIN_LOCKED: &str = "ADMIN_LOCKED";

/// 503 `TEMPORARILY_UNAVAILABLE` with `retryAfterSeconds`: every password-hashing slot stayed
/// taken. Never counted as a failed sign-in.
pub fn hashing_busy() -> AppError {
    AppError::new(
        503,
        codes::TEMPORARILY_UNAVAILABLE,
        "password hashing is busy",
    )
    .with_extra("retryAfterSeconds", 1)
}

pub fn invalid_credentials() -> AppError {
    AppError::new(401, INVALID_CREDENTIALS, "")
}

pub fn invalid_totp() -> AppError {
    AppError::new(401, INVALID_TOTP, "")
}

pub fn challenge_expired() -> AppError {
    AppError::new(401, CHALLENGE_EXPIRED, "")
}

pub fn totp_already_enrolled() -> AppError {
    AppError::new(409, TOTP_ALREADY_ENROLLED, "")
}

pub fn weak_password() -> AppError {
    AppError::new(400, WEAK_PASSWORD, "")
}

pub fn session_revoked() -> AppError {
    AppError::new(401, codes::SESSION_REVOKED, "")
}

pub fn admin_not_found() -> AppError {
    AppError::new(404, codes::NOT_FOUND, "")
}

pub fn password_change_required() -> AppError {
    AppError::new(403, PASSWORD_CHANGE_REQUIRED, "")
}

/// 401 for a token that does not parse.
pub fn invalid_token() -> AppError {
    AppError::unauthenticated("invalid or expired token")
}

/// `ADMIN_LOCKED` until `until`, the instant in the `until` detail (RFC 3339 UTC).
pub fn locked(until: DateTime<Utc>) -> AppError {
    AppError::new(403, ADMIN_LOCKED, "").with_details([FieldError::new(
        "until",
        until.to_rfc3339_opts(SecondsFormat::Secs, true),
    )])
}
