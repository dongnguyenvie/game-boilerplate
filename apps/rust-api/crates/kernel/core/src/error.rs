//! [`AppError`]: the one error a client sees: an HTTP status, a code from
//! [`codes`](crate::codes), a message for the log, optional field details, code-specific extras
//! and the wrapped cause (logged, never sent).

use std::error::Error as StdError;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::codes;

/// Explains one failing field or value (the `errors` members of a problem body).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FieldError {
    /// What is wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Where (`body.email`, `query.first`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// The offending value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

impl FieldError {
    /// A detail with a message and a location.
    pub fn new(location: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            location: Some(location.into()),
            value: None,
        }
    }

    /// Attaches the offending value.
    #[must_use]
    pub fn with_value(mut self, value: impl Into<Value>) -> Self {
        self.value = Some(value.into());
        self
    }
}

/// A client-visible refusal. Built by a module's `domain/errors.rs` constructors over the shared
/// [`codes`](crate::codes); library errors convert into it at the `app` boundary, never by string.
#[derive(Debug)]
pub struct AppError {
    status: u16,
    code: &'static str,
    message: String,
    details: Vec<FieldError>,
    extra: Map<String, Value>,
    cause: Option<Box<dyn StdError + Send + Sync>>,
}

impl AppError {
    /// Builds an error; an empty message defaults to the code.
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        let message = message.into();
        let message = if message.is_empty() {
            code.to_owned()
        } else {
            message
        };
        Self {
            status,
            code,
            message,
            details: Vec::new(),
            extra: Map::new(),
            cause: None,
        }
    }

    /// Attaches the internal cause (logged, never returned to the client).
    #[must_use]
    pub fn wrap(mut self, cause: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        self.cause = Some(cause.into());
        self
    }

    /// Appends field details.
    #[must_use]
    pub fn with_details(mut self, details: impl IntoIterator<Item = FieldError>) -> Self {
        self.details.extend(details);
        self
    }

    /// Sets the code-specific member `key` (camelCase: `retryAfterSeconds`, `purgeAt`…).
    #[must_use]
    pub fn with_extra(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.extra.insert(key.into(), value.into());
        self
    }

    /// HTTP status.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Stable code clients branch on.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// Message for the log (the problem `detail`); never parsed by clients.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Per-field details.
    pub fn details(&self) -> &[FieldError] {
        &self.details
    }

    /// Code-specific members.
    pub fn extra(&self) -> &Map<String, Value> {
        &self.extra
    }

    /// Whether this error has the given code and status.
    pub fn is(&self, other: &AppError) -> bool {
        self.code == other.code && self.status == other.status
    }

    /// `true` for a 5xx, which the HTTP layer logs.
    pub fn is_server_error(&self) -> bool {
        self.status >= 500
    }

    /// Every unexpected error: the cause is logged, never returned. 500 `INTERNAL`.
    pub fn internal(cause: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self::new(500, codes::INTERNAL, "internal error").wrap(cause)
    }

    /// 404 `NOT_FOUND`.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, codes::NOT_FOUND, message)
    }

    /// 400 with the given code.
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(400, code, message)
    }

    /// 401 `UNAUTHENTICATED`.
    pub fn unauthenticated(message: impl Into<String>) -> Self {
        Self::new(401, codes::UNAUTHENTICATED, message)
    }

    /// 403 with the given code.
    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(403, code, message)
    }

    /// 409 with the given code.
    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(409, code, message)
    }

    /// 422 `VALIDATION_FAILED` with field details.
    pub fn validation(details: impl IntoIterator<Item = FieldError>) -> Self {
        Self::new(422, codes::VALIDATION_FAILED, "validation failed").with_details(details)
    }

    /// 429 `RATE_LIMITED`.
    pub fn rate_limited() -> Self {
        Self::new(429, codes::RATE_LIMITED, "")
    }

    /// 429 `RATE_LIMITED` with `retryAfterSeconds`; the HTTP layer mirrors it into
    /// `Retry-After`.
    pub fn rate_limited_for(wait: std::time::Duration) -> Self {
        Self::rate_limited().with_retry_after(wait)
    }

    /// Adds `retryAfterSeconds`: `wait` in whole seconds, rounded up, at least 1.
    #[must_use]
    pub fn with_retry_after(self, wait: std::time::Duration) -> Self {
        let secs = (wait.as_secs_f64().ceil() as u64).max(1);
        self.with_extra("retryAfterSeconds", secs)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        if let Some(cause) = &self.cause {
            write!(f, ": {cause}")?;
        }
        Ok(())
    }
}

impl StdError for AppError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.cause
            .as_deref()
            .map(|c| c as &(dyn StdError + 'static))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn builders() {
        let e = AppError::new(418, codes::NOT_FOUND, "");
        assert_eq!(
            e.message(),
            codes::NOT_FOUND,
            "empty message defaults to the code"
        );
        assert_eq!(AppError::not_found("gone").message(), "gone");
        assert_eq!(AppError::not_found("").status(), 404);
        assert_eq!(AppError::unauthenticated("").status(), 401);
        assert_eq!(AppError::unauthenticated("").code(), codes::UNAUTHENTICATED);
        assert_eq!(
            AppError::bad_request(codes::INVALID_CURSOR, "").status(),
            400
        );
        assert_eq!(AppError::forbidden(codes::FORBIDDEN, "").status(), 403);
        assert_eq!(AppError::conflict(codes::INVALID_CURSOR, "").status(), 409);
        let rl = AppError::rate_limited();
        assert_eq!(
            (rl.status(), rl.code(), rl.message()),
            (429, codes::RATE_LIMITED, codes::RATE_LIMITED)
        );
        let int = AppError::internal(std::io::Error::other("boom"));
        assert_eq!((int.status(), int.code()), (500, codes::INTERNAL));
        assert!(int.is_server_error());
        assert!(!rl.is_server_error());

        let v = AppError::validation([FieldError::new("body.email", "bad").with_value("x")]);
        assert_eq!((v.status(), v.code()), (422, codes::VALIDATION_FAILED));
        assert_eq!(v.details().len(), 1);
        assert_eq!(v.details()[0].location.as_deref(), Some("body.email"));
        assert_eq!(v.details()[0].value, Some(Value::from("x")));

        let x = AppError::rate_limited()
            .with_extra("retryAfterSeconds", 30)
            .with_details([FieldError::new("a", "b")]);
        assert_eq!(x.extra()["retryAfterSeconds"], 30);
        assert_eq!(x.details().len(), 1);

        let w = AppError::rate_limited_for(std::time::Duration::from_millis(200));
        assert_eq!(
            (w.status(), w.extra()["retryAfterSeconds"].as_u64()),
            (429, Some(1))
        );
        let w = AppError::rate_limited_for(std::time::Duration::from_millis(60_001));
        assert_eq!(w.extra()["retryAfterSeconds"], 61);
    }

    #[test]
    fn is_and_cause() {
        let a = AppError::not_found("one");
        let b = AppError::not_found("two");
        assert!(a.is(&b), "same code and status, message ignored");
        assert!(!a.is(&AppError::new(404, codes::INTERNAL, "")));
        assert!(!a.is(&AppError::new(410, codes::NOT_FOUND, "")));

        let e = AppError::internal(std::io::Error::other("disk gone"));
        assert!(e.to_string().starts_with("INTERNAL: internal error"));
        assert!(e.to_string().ends_with(": disk gone"));
        assert_eq!(StdError::source(&e).unwrap().to_string(), "disk gone");
        let plain = AppError::not_found("x");
        assert_eq!(plain.to_string(), "NOT_FOUND: x");
        assert!(StdError::source(&plain).is_none());
    }
}
