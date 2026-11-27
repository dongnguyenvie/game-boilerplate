//! Refusals of the users module over the shared codes.

use rb_kernel_core::{AppError, codes};

use super::user::step_name;
use rb_kernel_core::enums::OnboardingStep;

/// 400 `INVALID_FIRST_NAME`.
pub fn invalid_first_name() -> AppError {
    AppError::bad_request(codes::INVALID_FIRST_NAME, "invalid first name")
}

/// 409 `IDENTITY_IN_USE`.
pub fn identity_in_use() -> AppError {
    AppError::conflict(codes::IDENTITY_IN_USE, "identity in use")
}

/// 409 `LAST_IDENTITY`.
pub fn last_identity() -> AppError {
    AppError::conflict(codes::LAST_IDENTITY, "last sign-in method")
}

/// 400 `INVALID_EMAIL`.
pub fn invalid_email() -> AppError {
    AppError::bad_request(codes::INVALID_EMAIL, "invalid email")
}

/// 400 `OTP_EXPIRED`.
pub fn otp_expired() -> AppError {
    AppError::bad_request(codes::OTP_EXPIRED, "code expired")
}

/// 404 `NOT_FOUND`.
pub fn not_found() -> AppError {
    AppError::new(404, codes::NOT_FOUND, "not found")
}

/// 400 `ONBOARDING_INCOMPLETE` with `nextStep`.
pub fn onboarding_incomplete_step(next: OnboardingStep) -> AppError {
    AppError::bad_request(codes::ONBOARDING_INCOMPLETE, "onboarding incomplete")
        .with_extra("nextStep", step_name(next))
}

/// 400 `ONBOARDING_INCOMPLETE` with `consentRequired`.
pub fn onboarding_incomplete_consent() -> AppError {
    AppError::bad_request(codes::ONBOARDING_INCOMPLETE, "onboarding incomplete")
        .with_extra("consentRequired", true)
}

/// 400 `RESTORE_UNAVAILABLE`: the token is unknown or used, or the account is not restorable.
pub fn restore_unavailable() -> AppError {
    AppError::bad_request(codes::RESTORE_UNAVAILABLE, "restore unavailable")
}

/// 403 `ACCOUNT_BANNED`.
pub fn account_banned() -> AppError {
    AppError::forbidden(codes::ACCOUNT_BANNED, "account banned")
}

/// 403 `ACCOUNT_SUSPENDED` with `until` (null when open ended).
pub fn account_suspended(until: Option<chrono::DateTime<chrono::Utc>>) -> AppError {
    AppError::forbidden(codes::ACCOUNT_SUSPENDED, "account suspended").with_extra(
        "until",
        until.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)),
    )
}
