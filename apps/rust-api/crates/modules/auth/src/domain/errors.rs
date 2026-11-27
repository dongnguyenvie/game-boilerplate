//! Refusals of the auth module over the shared codes. Each phase adds its own functions here.

use rb_kernel_core::{AppError, codes};

/// 401 `SESSION_REVOKED`.
pub fn session_revoked() -> AppError {
    AppError::new(401, codes::SESSION_REVOKED, "session revoked")
}

/// 403 `CONSENT_REQUIRED`.
pub fn consent_required() -> AppError {
    AppError::forbidden(codes::CONSENT_REQUIRED, "consent required")
}

/// 403 `CONSENT_OUTDATED`.
pub fn consent_outdated() -> AppError {
    AppError::forbidden(codes::CONSENT_OUTDATED, "consent outdated")
}

/// 401 `UNAUTHENTICATED` for a token that does not verify.
pub fn invalid_access_token() -> AppError {
    AppError::unauthenticated("invalid or expired access token")
}

/// 401 `UNAUTHENTICATED` for a session that ended.
pub fn session_ended() -> AppError {
    AppError::unauthenticated("session ended")
}

/// 400 `INVALID_EMAIL`.
pub fn invalid_email() -> AppError {
    AppError::bad_request(codes::INVALID_EMAIL, "invalid email")
}

/// 400 `INVALID_PHONE`.
pub fn invalid_phone() -> AppError {
    AppError::bad_request(codes::INVALID_PHONE, "invalid phone number")
}

/// 400 `PHONE_COUNTRY_NOT_ALLOWED`.
pub fn phone_country_not_allowed() -> AppError {
    AppError::bad_request(
        codes::PHONE_COUNTRY_NOT_ALLOWED,
        "phone country not allowed",
    )
}

/// 400 `OTP_EXPIRED`: unknown, expired, used or of the other kind.
pub fn otp_expired() -> AppError {
    AppError::bad_request(codes::OTP_EXPIRED, "code expired")
}

/// 400 `OTP_INVALID` (the caller adds `attemptsLeft`).
pub fn otp_invalid() -> AppError {
    AppError::bad_request(codes::OTP_INVALID, "wrong code")
}

/// 400 `OTP_LOCKED`.
pub fn otp_locked() -> AppError {
    AppError::bad_request(codes::OTP_LOCKED, "too many wrong codes")
}

/// 429 `OTP_COOLDOWN` (the caller adds `retryAfterSeconds`).
pub fn otp_cooldown() -> AppError {
    AppError::new(
        429,
        codes::OTP_COOLDOWN,
        "wait before asking for a new code",
    )
}

/// 429 `RATE_LIMITED` with its message (the caller adds `retryAfterSeconds`).
pub fn otp_rate_limited() -> AppError {
    AppError::new(429, codes::RATE_LIMITED, "too many requests")
}

/// 401 `INVALID_ID_TOKEN`.
pub fn invalid_id_token() -> AppError {
    AppError::new(401, codes::INVALID_ID_TOKEN, "invalid identity token")
}

/// 409 `IDENTITY_IN_USE`.
pub fn identity_in_use() -> AppError {
    AppError::conflict(codes::IDENTITY_IN_USE, "identity in use")
}

/// 403 `ACCOUNT_BANNED`.
pub fn account_banned() -> AppError {
    AppError::forbidden(codes::ACCOUNT_BANNED, "account banned")
}

/// 403 `ACCOUNT_PENDING_DELETION` (the caller adds `purgeAt` and `restoreToken`).
pub fn account_pending_deletion() -> AppError {
    AppError::forbidden(codes::ACCOUNT_PENDING_DELETION, "account pending deletion")
}
