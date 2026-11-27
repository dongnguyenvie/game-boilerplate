//! The middleware of every request: access log, request
//! deadline, panic catch, CORS, and the 404 / 405 fallbacks. The order is set in
//! [`router::build`](crate::router::build).

use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use rb_kernel_core::{AppError, codes};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::context::{HEADER_REQUEST_ID, RequestContext};
use crate::error::{problem_response, quiet_problem_response};

/// The probes the access log skips.
const PROBES: [&str; 2] = ["/healthz", "/readyz"];

/// One line per request, the probes skipped: a 503 (a request past its deadline or a dependency
/// down) at WARN, any other 5xx at ERROR, the rest at INFO.
pub(crate) async fn access_log(req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let uri_path = req.uri().path().to_owned();
    let path = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(String::new, |p| p.as_str().to_owned());
    let ctx = req
        .extensions()
        .get::<RequestContext>()
        .cloned()
        .unwrap_or_default();

    let res = next.run(req).await;

    if PROBES.contains(&uri_path.as_str()) {
        return res;
    }
    let status = res.status().as_u16();
    let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
    macro_rules! line {
        ($level:ident) => {
            tracing::$level!(
                method = %method,
                path = %path,
                status,
                duration_ms,
                request_id = %ctx.request_id,
                ip = %ctx.client.ip,
                "request"
            )
        };
    }
    match status {
        503 => line!(warn),
        500.. => line!(error),
        _ => line!(info),
    }
    res
}

/// The deadline settings: `REQUEST_TIMEOUT_MS` and the paths without a deadline.
#[derive(Debug, Clone)]
pub(crate) struct TimeoutSettings {
    pub(crate) timeout: Duration,
    pub(crate) skip: Arc<[String]>,
}

/// Bounds every operation by `REQUEST_TIMEOUT_MS`: past it the handler is
/// dropped and the request answers 503 `TEMPORARILY_UNAVAILABLE`, logged at WARN with its route.
/// Paths equal to or below one of `skip` (the realtime socket, the provider webhooks) have no
/// deadline; a zero timeout sets none.
pub(crate) async fn request_timeout(
    State(settings): State<TimeoutSettings>,
    req: Request,
    next: Next,
) -> Response {
    if settings.timeout.is_zero() || skipped(req.uri().path(), &settings.skip) {
        return next.run(req).await;
    }
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| req.uri().path().to_owned(), |p| p.as_str().to_owned());
    let request_id = req
        .extensions()
        .get::<RequestContext>()
        .map(|c| c.request_id.clone())
        .unwrap_or_default();
    match tokio::time::timeout(settings.timeout, next.run(req)).await {
        Ok(res) => res,
        Err(_) => {
            tracing::warn!(route = %route, request_id = %request_id, "request timed out");
            quiet_problem_response(&AppError::new(
                503,
                codes::TEMPORARILY_UNAVAILABLE,
                "request timed out",
            ))
        }
    }
}

/// A path equal to one of `prefixes` or below it.
pub(crate) fn skipped(path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|p| {
        let p = p.trim_end_matches('/');
        path == p
            || path
                .strip_prefix(p)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// A panic answers 500 `INTERNAL`; the request-context middleware logs it with the request id.
pub(crate) fn panic_response(panic: Box<dyn Any + Send + 'static>) -> Response {
    let msg = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("panic");
    problem_response(&AppError::internal(format!("panic: {msg}")))
}

/// The request headers a browser or mobile client may send.
const ALLOWED_REQUEST_HEADERS: [&str; 8] = [
    "authorization",
    "content-type",
    "accept",
    "accept-language",
    HEADER_REQUEST_ID,
    "x-device-id",
    "x-platform",
    "x-app-version",
];

/// CORS of `CORS_ALLOWED_ORIGINS`: exact origins (trailing `/` trimmed) with credentials,
/// `X-Request-Id` and `Retry-After` exposed, preflight with the allowed methods, headers and a 600
/// s max age. `None` when no origin is allowed (no CORS headers at all).
pub(crate) fn cors(origins: &[String]) -> Option<CorsLayer> {
    let origins: Vec<HeaderValue> = origins
        .iter()
        .map(|o| o.trim().trim_end_matches('/'))
        .filter(|o| !o.is_empty())
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    if origins.is_empty() {
        return None;
    }
    Some(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_credentials(true)
            .expose_headers([
                HeaderName::from_static(HEADER_REQUEST_ID),
                header::RETRY_AFTER,
            ])
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
                Method::OPTIONS,
            ])
            .allow_headers(ALLOWED_REQUEST_HEADERS.map(HeaderName::from_static))
            .max_age(Duration::from_secs(600)),
    )
}

/// 404 `NOT_FOUND` "no such route".
pub(crate) async fn not_found() -> Response {
    problem_response(&AppError::not_found("no such route"))
}

/// 405 `METHOD_NOT_ALLOWED`.
pub(crate) async fn method_not_allowed() -> Response {
    problem_response(&AppError::new(
        StatusCode::METHOD_NOT_ALLOWED.as_u16(),
        codes::METHOD_NOT_ALLOWED,
        "",
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::{Request, StatusCode};

    use super::skipped;
    use crate::Readiness;
    use crate::testutil::*;

    #[tokio::test]
    async fn cors_like_go() {
        let app = app();
        let preflight = Request::builder()
            .method("OPTIONS")
            .uri("/v1/ping")
            .header("origin", "https://app.example.com")
            .header("access-control-request-method", "DELETE")
            .header(
                "access-control-request-headers",
                "authorization,x-device-id",
            )
            .body(axum::body::Body::empty())
            .unwrap();
        let res = call(&app, preflight).await;
        let h = res.headers();
        assert_eq!(h["access-control-allow-origin"], "https://app.example.com");
        assert_eq!(h["access-control-allow-credentials"], "true");
        assert_eq!(h["access-control-max-age"], "600");
        let methods = h["access-control-allow-methods"].to_str().unwrap();
        for m in ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
            assert!(methods.contains(m), "{methods}");
        }
        let headers = h["access-control-allow-headers"].to_str().unwrap();
        for n in ["authorization", "x-request-id", "x-device-id", "x-platform"] {
            assert!(headers.contains(n), "{headers}");
        }

        // A listed origin on a simple request: credentials and the exposed headers.
        let req = Request::builder()
            .uri("/v1/ping")
            .header("origin", "https://app.example.com")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = call(&app, req).await;
        assert_eq!(
            res.headers()["access-control-allow-origin"],
            "https://app.example.com"
        );
        let exposed = res.headers()["access-control-expose-headers"]
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        assert!(exposed.contains("x-request-id") && exposed.contains("retry-after"));

        // An unlisted origin gets no allow-origin.
        let req = Request::builder()
            .uri("/v1/ping")
            .header("origin", "https://evil.example.com")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = call(&app, req).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key("access-control-allow-origin"));

        // No origin configured: no CORS headers at all.
        let mut s = settings();
        s.cors_allowed_origins = vec![];
        let app = app_with(&s, &Readiness::default());
        let req = Request::builder()
            .uri("/v1/ping")
            .header("origin", "https://app.example.com")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = call(&app, req).await;
        assert!(!res.headers().contains_key("access-control-allow-origin"));
    }

    #[tokio::test(start_paused = true)]
    async fn request_deadline() {
        let mut s = settings();
        s.request_timeout = std::time::Duration::from_millis(50);
        let app = app_with(&s, &Readiness::default());
        let (status, _, body) = json_of(call(&app, get_req("/v1/slow")).await).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], "TEMPORARILY_UNAVAILABLE");
        // The realtime socket path has no deadline.
        let res = call(&app, get_req("/v1/realtime/slow")).await;
        assert_eq!(res.status(), StatusCode::OK);
        // A zero timeout sets none.
        s.request_timeout = std::time::Duration::ZERO;
        let app = app_with(&s, &Readiness::default());
        assert_eq!(call(&app, get_req("/v1/slow")).await.status(), 200);
    }

    #[test]
    fn skipped_matches_path_or_below() {
        let p = vec!["/v1/webhooks".to_owned(), "/v1/realtime/".to_owned()];
        assert!(skipped("/v1/webhooks", &p));
        assert!(skipped("/v1/webhooks/stripe", &p));
        assert!(skipped("/v1/realtime", &p));
        assert!(!skipped("/v1/webhooksx", &p));
        assert!(!skipped("/v1/ping", &p));
    }

    #[tokio::test]
    async fn panic_is_500_problem() {
        let (_, _g) = capture_logs();
        let req = Request::builder()
            .uri("/v1/boom")
            .header("x-request-id", "rid-1")
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, h, body) = json_of(call(&app(), req).await).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(h["content-type"], "application/problem+json");
        assert_eq!(body["code"], "INTERNAL");
        assert_eq!(body["requestId"], "rid-1");
        assert!(
            !body.to_string().contains("kaboom"),
            "the panic text leaked"
        );
    }

    #[tokio::test]
    async fn not_found_and_method_not_allowed() {
        let app = app();
        let (status, h, body) = json_of(call(&app, get_req("/nope")).await).await;
        assert_eq!(status, 404);
        assert_eq!(h["content-type"], "application/problem+json");
        assert_eq!(body["code"], "NOT_FOUND");
        assert_eq!(body["title"], "Not Found");
        assert!(body["requestId"].as_str().is_some_and(|s| !s.is_empty()));

        let (status, h, body) = json_of(call(&app, json_req("POST", "/v1/ping", "{}")).await).await;
        assert_eq!(status, 405);
        assert_eq!(h["content-type"], "application/problem+json");
        assert_eq!(body["code"], "METHOD_NOT_ALLOWED");
    }

    #[tokio::test]
    async fn access_log_levels() {
        let (buf, _g) = capture_logs();
        let app = app();
        call(&app, get_req("/healthz")).await;
        call(&app, get_req("/readyz")).await;
        assert!(!buf.text().contains("request"), "probes are not logged");

        call(&app, get_req("/v1/ping")).await;
        let text = buf.text();
        let line = text
            .lines()
            .find(|l| l.contains("path=/v1/ping"))
            .expect(&text);
        assert!(
            line.contains("INFO") && line.contains("status=200"),
            "{line}"
        );

        call(&app, get_req("/v1/fail")).await;
        let text = buf.text();
        let line = text
            .lines()
            .find(|l| l.contains("path=/v1/fail") && l.contains("status=500"))
            .expect(&text);
        assert!(line.contains("ERROR"), "{line}");

        // A 503 is WARN.
        let mut s = settings();
        s.request_timeout = std::time::Duration::from_millis(20);
        let app = app_with(&s, &Readiness::default());
        call(&app, get_req("/v1/slow")).await;
        let text = buf.text();
        let line = text
            .lines()
            .find(|l| l.contains("path=/v1/slow") && l.contains("status=503"))
            .expect(&text);
        assert!(line.contains("WARN"), "{line}");
    }
}
