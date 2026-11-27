//! [`HttpError`]: an [`AppError`] answered as `application/problem+json`. The
//! response carries a [`ProblemBody`] extension, so the
//! request-context middleware fills `requestId` and logs a 5xx with it (the cause is logged, never
//! sent).

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rb_kernel_core::{AppError, Problem, problem};

/// What handlers return: `Result<T, HttpError>`.
pub type HttpResult<T> = Result<T, HttpError>;

/// The error type of every handler; `?` converts an [`AppError`] into it.
#[derive(Debug)]
pub struct HttpError(pub AppError);

impl From<AppError> for HttpError {
    fn from(err: AppError) -> Self {
        Self(err)
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        problem_response(&self.0)
    }
}

/// The problem of a response, kept in its extensions until the request-context middleware renders
/// it with the request id.
#[derive(Debug, Clone)]
pub(crate) struct ProblemBody {
    pub(crate) problem: Problem,
    /// The error line to log at ERROR with the request id (a 5xx with its cause), if any.
    pub(crate) log: Option<String>,
}

/// Answers `err`; a 5xx is logged with its cause by the request-context middleware.
pub fn problem_response(err: &AppError) -> Response {
    let log = err.is_server_error().then(|| err.to_string());
    render(Problem::from_error(err, None), log)
}

/// Answers `err` without the ERROR line (the caller logged it already, at its own level: the
/// request deadline at WARN, `/readyz` not at all).
pub fn quiet_problem_response(err: &AppError) -> Response {
    render(Problem::from_error(err, None), None)
}

fn render(problem: Problem, log: Option<String>) -> Response {
    let mut res = body_response(&problem);
    res.extensions_mut().insert(ProblemBody { problem, log });
    res
}

/// Serialises `problem` with its status and content type, plus `Retry-After` when a 429
/// or 503 carries `extra.retryAfterSeconds`.
pub(crate) fn body_response(problem: &Problem) -> Response {
    let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_vec(problem).unwrap_or_default();
    let mut res = (status, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(problem::CONTENT_TYPE),
    );
    let retryable = matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
    );
    if let (true, Some(secs)) = (
        retryable,
        problem
            .extra
            .get(RETRY_AFTER_SECONDS)
            .and_then(|v| v.as_u64()),
    ) {
        res.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    }
    res
}

/// The problem extra that carries the wait of a refusal, mirrored into `Retry-After`.
const RETRY_AFTER_SECONDS: &str = "retryAfterSeconds";

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse;
    use rb_kernel_core::{AppError, FieldError};

    use super::HttpError;
    use crate::testutil::*;

    #[tokio::test]
    async fn http_error_body() {
        let err = AppError::validation([FieldError::new("body.name", "required")]);
        let res = HttpError(err).into_response();
        assert_eq!(res.status(), 422);
        assert_eq!(res.headers()["content-type"], "application/problem+json");
        let (_, _, body) = json_of(res).await;
        assert_eq!(body["status"], 422);
        assert_eq!(body["code"], "VALIDATION_FAILED");
        assert_eq!(body["title"], "Unprocessable Entity");
        assert_eq!(body["errors"][0]["location"], "body.name");
        assert_eq!(body["errors"][0]["message"], "required");

        let err = AppError::new(409, "CONFLICT", "taken").with_extra("retryAfterSeconds", 3);
        let (status, _, body) = json_of(HttpError(err).into_response()).await;
        assert_eq!(status, 409);
        assert_eq!(body["detail"], "taken");
        assert_eq!(body["extra"]["retryAfterSeconds"], 3);
        assert!(body.get("errors").is_none());
    }

    #[tokio::test]
    async fn retry_after_header_mirrors_the_extra() {
        // A 429 (or 503) with retryAfterSeconds sends the same seconds as Retry-After
        let err = AppError::rate_limited_for(std::time::Duration::from_millis(1500));
        let res = HttpError(err).into_response();
        assert_eq!(res.status(), 429);
        assert_eq!(res.headers()["retry-after"], "2");
        let (_, _, body) = json_of(res).await;
        assert_eq!(body["extra"]["retryAfterSeconds"], 2);

        let busy =
            AppError::new(503, "TEMPORARILY_UNAVAILABLE", "").with_extra("retryAfterSeconds", 1);
        assert_eq!(
            HttpError(busy).into_response().headers()["retry-after"],
            "1"
        );
        // not a 429/503, or no extra: no header
        let other = AppError::new(409, "CONFLICT", "").with_extra("retryAfterSeconds", 3);
        assert!(
            HttpError(other)
                .into_response()
                .headers()
                .get("retry-after")
                .is_none()
        );
        let bare = AppError::new(429, "RATE_LIMITED", "");
        assert!(
            HttpError(bare)
                .into_response()
                .headers()
                .get("retry-after")
                .is_none()
        );
    }

    #[tokio::test]
    async fn server_error_hides_cause() {
        let (buf, _g) = capture_logs();
        let (status, _, body) = json_of(call(&app(), get_req("/v1/fail")).await).await;
        assert_eq!(status, 500);
        assert_eq!(body["code"], "INTERNAL");
        assert!(!body.to_string().contains("secret database detail"));
        assert!(
            buf.text().contains("secret database detail"),
            "the log carries the cause"
        );
    }
}
