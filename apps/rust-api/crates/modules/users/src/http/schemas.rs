//! Shapes shared by several operations, the consent extractor and the manual validation.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::{DateTime, Utc};
use rb_kernel_core::enums::Locale;
use rb_kernel_core::{AppError, FieldError};
use rb_kernel_http::{HttpError, MemberAuth};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::app::{
    ContactChangeRequest as ContactChange, Me, MemberIdentity as IdentityRow, MemberRow, UseCases,
};

/// The signed-in member who also holds the current consent: `MemberAuth`, then the consent guard,
/// in that order. Every operation of this module takes it.
pub struct ConsentedMember {
    pub user_id: String,
}

impl FromRequestParts<Arc<UseCases>> for ConsentedMember {
    type Rejection = HttpError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<UseCases>,
    ) -> Result<Self, Self::Rejection> {
        let MemberAuth(m) = MemberAuth::from_request_parts(parts, state).await?;
        state.require_consent(&m.user_id).await?;
        Ok(Self { user_id: m.user_id })
    }
}

/// A 422 for one refused field.
pub fn invalid(location: &str, message: &str) -> AppError {
    AppError::validation([FieldError::new(location, message)])
}

// The onboarding status of an account.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OnboardingStatus {
    completed: bool,
    next_step: String,
}

// My account.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MyAccount {
    id: String,
    #[schema(required = true)]
    email: Option<String>,
    #[schema(required = true)]
    phone: Option<String>,
    status: String,
    #[schema(required = true)]
    first_name: Option<String>,
    time_zone: String,
    locale: String,
    #[schema(required = true)]
    onboarding_completed_at: Option<DateTime<Utc>>,
    onboarding: OnboardingStatus,
}

impl From<Me> for MyAccount {
    fn from(m: Me) -> Self {
        Self {
            id: m.id,
            email: m.email,
            phone: m.phone,
            status: m.status,
            first_name: m.first_name,
            time_zone: m.time_zone,
            locale: m.locale,
            onboarding_completed_at: m.onboarding_completed_at,
            onboarding: OnboardingStatus {
                completed: m.onboarding.completed,
                next_step: m.onboarding.next_step.as_str().to_owned(),
            },
        }
    }
}

// The response of `me`, `updateOnboarding`, `completeOnboarding` and `updateLocale`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MeOutputBody {
    me: MyAccount,
}

impl From<Me> for MeOutputBody {
    fn from(m: Me) -> Self {
        Self { me: m.into() }
    }
}

// A member of the directory.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberCard {
    id: String,
    name: String,
}

impl From<MemberRow> for MemberCard {
    fn from(m: MemberRow) -> Self {
        Self {
            id: m.id,
            name: m.name,
        }
    }
}

// `Locale` on the wire.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
pub enum LocaleChoice {
    #[serde(rename = "en")]
    En,
    #[serde(rename = "vi")]
    Vi,
}

impl From<LocaleChoice> for Locale {
    fn from(l: LocaleChoice) -> Self {
        match l {
            LocaleChoice::En => Self::En,
            LocaleChoice::Vi => Self::Vi,
        }
    }
}

// One linked sign-in method.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberIdentity {
    id: String,
    provider: String,
    #[schema(required = true)]
    email: Option<String>,
    /// E.164, PHONE identity only
    #[schema(required = true)]
    phone: Option<String>,
    created_at: DateTime<Utc>,
}

impl From<IdentityRow> for MemberIdentity {
    fn from(i: IdentityRow) -> Self {
        Self {
            id: i.id,
            provider: i.provider,
            email: i.email,
            phone: i.phone,
            created_at: i.created_at,
        }
    }
}

// The linked identity.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IdentityOutputBody {
    identity: MemberIdentity,
}

impl From<IdentityRow> for IdentityOutputBody {
    fn from(i: IdentityRow) -> Self {
        Self { identity: i.into() }
    }
}

// A pending change of email or phone.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContactChangeRequest {
    resend_available_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

// The pending change.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactChangeOutputBody {
    request: ContactChangeRequest,
}

impl From<ContactChange> for ContactChangeOutputBody {
    fn from(r: ContactChange) -> Self {
        Self {
            request: ContactChangeRequest {
                resend_available_at: r.resend_available_at,
                expires_at: r.expires_at,
            },
        }
    }
}

// The 6-digit code.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfirmCodeInput {
    #[schema(pattern = r"^\s*\d{6}\s*$")]
    pub code: String,
}

impl ConfirmCodeInput {
    /// The code, or a 422 for a `pattern` mismatch.
    pub fn checked(self) -> Result<String, AppError> {
        let t = self.code.trim();
        if t.len() == 6 && t.bytes().all(|b| b.is_ascii_digit()) {
            Ok(self.code)
        } else {
            Err(invalid(
                "body.code",
                "expected string to match pattern ^\\s*\\d{6}\\s*$",
            ))
        }
    }
}

// The language of a code message.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
pub enum OtpLocaleInput {
    #[serde(rename = "en")]
    En,
    #[serde(rename = "vi")]
    Vi,
}

impl From<OtpLocaleInput> for Locale {
    fn from(l: OtpLocaleInput) -> Self {
        match l {
            OtpLocaleInput::En => Self::En,
            OtpLocaleInput::Vi => Self::Vi,
        }
    }
}
