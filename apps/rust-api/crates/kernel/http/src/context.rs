//! [`RequestContext`]: the request id and the client of a request.
//! Handlers take it as an extractor; use cases receive the plain values.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::error::{ProblemBody, body_response};

/// Carries the request id in and out.
pub const HEADER_REQUEST_ID: &str = "x-request-id";

/// Who sent the request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Client {
    /// The address `TRUST_PROXY_HOPS` entries from the right of `X-Forwarded-For`, else the peer.
    pub ip: String,
    /// `User-Agent`, empty when absent.
    pub user_agent: String,
}

/// Per-request values set by [`request_context`]. The signed-in member or admin is not here: the
/// auth module plan adds its own extractors (`CurrentMember`, `CurrentAdmin`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestContext {
    /// The incoming `X-Request-Id` when well formed, else a new UUID v7.
    pub request_id: String,
    /// The client.
    pub client: Client,
}

impl<S: Send + Sync> FromRequestParts<S> for RequestContext {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<RequestContext>()
            .cloned()
            .unwrap_or_default())
    }
}

/// The middleware state: how many proxies to trust.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ContextSettings {
    pub(crate) trust_proxy_hops: u32,
}

/// Outermost middleware: sets the [`RequestContext`], echoes `X-Request-Id`, renders every problem
/// body with its `requestId` and logs a 5xx with its cause.
pub(crate) async fn request_context(
    State(settings): State<ContextSettings>,
    mut req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    let request_id = headers
        .get(HEADER_REQUEST_ID)
        .and_then(|v| v.to_str().ok())
        .filter(|id| valid_request_id(id))
        .map_or_else(rb_kernel_core::ids::new_string, str::to_owned);
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip().to_string())
        .unwrap_or_default();
    let client = Client {
        ip: client_ip(&peer, forwarded_for(headers), settings.trust_proxy_hops),
        user_agent: header_str(headers, header::USER_AGENT.as_str()).to_owned(),
    };
    let ctx = RequestContext { request_id, client };
    req.extensions_mut().insert(ctx.clone());

    let mut res = next.run(req).await;

    if let Some(ProblemBody { mut problem, log }) = res.extensions_mut().remove::<ProblemBody>() {
        if let Some(line) = log {
            tracing::error!(request_id = %ctx.request_id, err = %line, "request failed");
        }
        problem.request_id = Some(ctx.request_id.clone());
        let headers = std::mem::take(res.headers_mut());
        let mut rendered = body_response(&problem);
        for (name, value) in &headers {
            if name != header::CONTENT_LENGTH {
                rendered.headers_mut().insert(name, value.clone());
            }
        }
        res = rendered;
    }
    if let Ok(value) = HeaderValue::from_str(&ctx.request_id) {
        res.headers_mut().insert(HEADER_REQUEST_ID, value);
    }
    res
}

/// `^[A-Za-z0-9._-]{1,128}$`.
pub(crate) fn valid_request_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The address `hops` entries from the right of `X-Forwarded-For` (hops 0 or no header: the
/// peer). Never trust more hops than there are proxies.
pub fn client_ip(peer: &str, forwarded_for: &str, hops: u32) -> String {
    if hops == 0 || forwarded_for.is_empty() {
        return peer.to_owned();
    }
    let parts: Vec<&str> = forwarded_for.split(',').collect();
    let i = parts.len().saturating_sub(hops as usize);
    let ip = parts.get(i).map_or("", |p| p.trim());
    if ip.parse::<IpAddr>().is_ok() {
        ip.to_owned()
    } else {
        peer.to_owned()
    }
}

fn forwarded_for(headers: &HeaderMap) -> &str {
    header_str(headers, "x-forwarded-for")
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use axum::http::Request;

    use super::{client_ip, valid_request_id};
    use crate::testutil::*;

    fn with_id(id: &str) -> Request<axum::body::Body> {
        Request::builder()
            .uri("/v1/ping")
            .header("x-request-id", id)
            .body(axum::body::Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn request_id_kept_or_replaced() {
        let app = app();
        let res = call(&app, with_id("abc.DEF_123-x")).await;
        assert_eq!(res.headers()["x-request-id"], "abc.DEF_123-x");

        for bad in ["has space", "semi;colon", &"a".repeat(129)] {
            let res = call(&app, with_id(bad)).await;
            let id = res.headers()["x-request-id"].to_str().unwrap().to_owned();
            assert_ne!(id, bad);
            let u = uuid_version(&id);
            assert_eq!(u, '7', "{id}");
        }
        let res = call(&app, get_req("/v1/ping")).await;
        assert_eq!(
            uuid_version(res.headers()["x-request-id"].to_str().unwrap()),
            '7'
        );
        assert!(valid_request_id("a") && !valid_request_id("") && !valid_request_id("é"));
    }

    fn uuid_version(id: &str) -> char {
        assert_eq!(id.len(), 36, "{id}");
        id.as_bytes()[14] as char
    }

    #[test]
    fn client_ip_from_the_right() {
        assert_eq!(
            client_ip("9.9.9.9", "1.1.1.1, 2.2.2.2, 3.3.3.3", 0),
            "9.9.9.9"
        );
        assert_eq!(client_ip("9.9.9.9", "", 1), "9.9.9.9");
        assert_eq!(
            client_ip("9.9.9.9", "1.1.1.1, 2.2.2.2, 3.3.3.3", 1),
            "3.3.3.3"
        );
        assert_eq!(
            client_ip("9.9.9.9", "1.1.1.1, 2.2.2.2, 3.3.3.3", 2),
            "2.2.2.2"
        );
        // More hops than entries: the leftmost.
        assert_eq!(client_ip("9.9.9.9", "1.1.1.1, 2.2.2.2", 5), "1.1.1.1");
        // Junk falls back to the peer.
        assert_eq!(client_ip("9.9.9.9", "1.1.1.1, nonsense", 1), "9.9.9.9");
    }

    #[tokio::test]
    async fn problem_carries_request_id() {
        let res = call(&app(), with_id_path("/nope", "rid-42")).await;
        let (_, h, body) = json_of(res).await;
        assert_eq!(body["requestId"], "rid-42");
        assert_eq!(h["x-request-id"], "rid-42");
    }

    fn with_id_path(path: &str, id: &str) -> Request<axum::body::Body> {
        Request::builder()
            .uri(path)
            .header("x-request-id", id)
            .body(axum::body::Body::empty())
            .unwrap()
    }
}
