//! Shapes shared by several operations: the staff profile, the session, the caller of a request,
//! the rate limit refusal, the allow-temporary staff extractor and the 422 field checks.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::header;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use rb_kernel_core::{AppError, FieldError};
use rb_kernel_http::{HttpError, Json, RequestContext};
use serde::Serialize;
use utoipa::ToSchema;

use crate::app::{RateKey, UseCases};
use crate::domain::{Caller, IssuedSession, Me, StaffToken};

// The signed-in staff account as the console shows it.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = Me)]
pub struct MeBody {
    id: String,
    email: String,
    role: String,
    /// resource:verb keys the role grants; the server decides, the UI only hides
    #[schema(required = true)]
    permissions: Option<Vec<String>>,
    totp_enabled: bool,
    must_change_password: bool,
}

impl From<Me> for MeBody {
    fn from(m: Me) -> Self {
        Self {
            id: m.id,
            email: m.email,
            role: m.role,
            // `null` for a role without permissions.
            permissions: (!m.permissions.is_empty()).then_some(m.permissions),
            totp_enabled: m.totp_enabled,
            must_change_password: m.must_change_password,
        }
    }
}

// A staff session.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = Session)]
pub struct SessionBody {
    access_token: String,
    access_token_expires_at: DateTime<Utc>,
    refresh_token: String,
    /// Absolute end of the session (12 h after sign-in)
    refresh_token_expires_at: DateTime<Utc>,
    admin: MeBody,
    /// Shown once, only when the authenticator was just confirmed
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery_codes: Option<Vec<String>>,
}

impl From<IssuedSession> for SessionBody {
    fn from(s: IssuedSession) -> Self {
        Self {
            access_token: s.access_token,
            access_token_expires_at: s.access_token_expires_at,
            refresh_token: s.refresh_token,
            refresh_token_expires_at: s.refresh_token_expires_at,
            admin: s.admin.into(),
            recovery_codes: (!s.recovery_codes.is_empty()).then_some(s.recovery_codes),
        }
    }
}

// A plain acknowledgement.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = OK)]
pub struct OkBody {
    ok: bool,
}

impl OkBody {
    pub fn yes() -> Self {
        Self { ok: true }
    }
}

/// The caller of the request as audit rows store it.
pub fn caller(ctx: &RequestContext) -> Caller {
    Caller {
        ip: ctx.client.ip.clone(),
        user_agent: ctx.client.user_agent.clone(),
        request_id: ctx.request_id.clone(),
    }
}

/// A 429 `RATE_LIMITED` with `Retry-After` in whole seconds, rounded up, when `key` is spent for
/// the caller's IP.
pub async fn limited(cases: &UseCases, key: RateKey, ctx: &RequestContext) -> Option<Response> {
    let wait = cases.retry_after(key, &ctx.client.ip).await?;
    Some(HttpError(AppError::rate_limited_for(wait)).into_response())
}

/// The JSON of `out`, or the problem of the error.
pub fn respond<T: Serialize>(out: Result<T, AppError>) -> Response {
    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}

/// A 422 for one refused field.
pub fn invalid(location: &str, message: &str) -> AppError {
    AppError::validation([FieldError::new(location, message)])
}

/// A 422 when `value` is shorter than `min` or longer than `max` characters
/// (`minLength` / `maxLength`).
pub fn check_len(
    location: &str,
    value: &str,
    min: usize,
    max: Option<usize>,
) -> Result<(), AppError> {
    let n = value.chars().count();
    if n < min {
        return Err(invalid(location, &format!("expected length >= {min}")));
    }
    if let Some(max) = max
        && n > max
    {
        return Err(invalid(location, &format!("expected length <= {max}")));
    }
    Ok(())
}

/// A 422 when `value` is not an address (`format: email`); a best-effort check: one
/// `@` with text on both sides and no whitespace.
pub fn check_email(location: &str, value: &str) -> Result<(), AppError> {
    let ok = match value.trim().rsplit_once('@') {
        Some((local, domain)) => {
            !local.is_empty() && !domain.is_empty() && !value.trim().contains(char::is_whitespace)
        }
        None => false,
    };
    if !ok {
        return Err(invalid(location, "expected string to be RFC 5322 email"));
    }
    Ok(())
}

/// The signed-in staff account, also while it must still change its password (me, sign-out and
/// change-password).
pub struct SignedIn(pub StaffToken);

impl FromRequestParts<Arc<UseCases>> for SignedIn {
    type Rejection = HttpError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<UseCases>,
    ) -> Result<Self, Self::Rejection> {
        let token =
            bearer(parts).ok_or_else(|| AppError::unauthenticated("missing bearer token"))?;
        Ok(Self(state.validate_admin_token(token, true).await?))
    }
}

/// The token of `Authorization: Bearer <token>`, as the kernel guard reads it (its helper is
/// private): the scheme case-insensitive, the rest trimmed.
fn bearer(parts: &Parts) -> Option<&str> {
    const PREFIX: &str = "bearer ";
    let h = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    if h.len() <= PREFIX.len() || !h.is_char_boundary(PREFIX.len()) {
        return None;
    }
    let (scheme, rest) = h.split_at(PREFIX.len());
    scheme.eq_ignore_ascii_case(PREFIX).then(|| rest.trim())
}
