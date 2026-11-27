//! [`build`]: the module routers merged under `/v1`, the probes, the contract routes and the
//! middleware stack.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, header};
use axum::response::IntoResponse;
use axum::routing::get;
use tower::ServiceBuilder;
use tower_http::catch_panic::CatchPanicLayer;
use utoipa::openapi::OpenApi;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::context::{ContextSettings, request_context};
use crate::health::{self, Readiness};
use crate::middleware::{self as mw, TimeoutSettings};
use crate::openapi;

/// Base path of every module operation.
pub const BASE_PATH: &str = "/v1";

/// A module's routes and their contract, its state already applied.
pub type ModuleRouter = OpenApiRouter;

/// Default body limit: 1 MiB.
pub const DEFAULT_BODY_LIMIT: usize = 1024 * 1024;

/// The routes without the request deadline: the realtime socket and the provider
/// webhooks.
pub fn no_deadline_paths() -> Vec<String> {
    ["/realtime", "/webhooks", "/email/events"]
        .iter()
        .map(|p| format!("{BASE_PATH}{p}"))
        .collect()
}

/// The HTTP settings from config.
#[derive(Debug, Clone)]
pub struct HttpSettings {
    /// `CORS_ALLOWED_ORIGINS`.
    pub cors_allowed_origins: Vec<String>,
    /// `TRUST_PROXY_HOPS`.
    pub trust_proxy_hops: u32,
    /// `REQUEST_TIMEOUT_MS`.
    pub request_timeout: Duration,
    /// Paths without a deadline ([`no_deadline_paths`]).
    pub no_deadline: Vec<String>,
    /// Largest request body.
    pub body_limit: usize,
    /// Serve `/openapi.json` and `/openapi.yaml` (not in production unless
    /// `PUBLIC_API_DOCS=true`).
    pub serve_contract: bool,
}

impl HttpSettings {
    /// The settings of `cfg`.
    pub fn from_config(cfg: &rb_kernel_config::Config) -> Self {
        Self {
            cors_allowed_origins: cfg.http.cors_allowed_origins.clone(),
            trust_proxy_hops: cfg.http.trust_proxy_hops,
            request_timeout: cfg.limits.request_timeout,
            no_deadline: no_deadline_paths(),
            body_limit: DEFAULT_BODY_LIMIT,
            serve_contract: !cfg.is_production() || cfg.http.public_api_docs,
        }
    }
}

/// The contract alone: the base document, `/healthz` and every module under `/v1`, with the
/// default problem responses. No database, no network (`rb_bin_cli openapi`).
pub fn document(modules: Vec<ModuleRouter>) -> OpenApi {
    let (_, doc) = assemble(modules).split_for_parts();
    finish(doc)
}

fn assemble(modules: Vec<ModuleRouter>) -> ModuleRouter {
    let v1 = modules
        .into_iter()
        .fold(OpenApiRouter::new(), OpenApiRouter::merge);
    OpenApiRouter::with_openapi(openapi::base())
        .routes(routes!(health::healthz))
        .nest(BASE_PATH, v1)
}

fn finish(mut doc: OpenApi) -> OpenApi {
    openapi::add_default_problem(&mut doc);
    doc
}

/// The whole HTTP app and its contract. Middleware, outermost first: request context (id, client,
/// problem `requestId`, 5xx log), access log, CORS, panic catch, request deadline, body limit.
pub fn build(
    settings: &HttpSettings,
    modules: Vec<ModuleRouter>,
    readiness: &Readiness,
) -> (Router, OpenApi) {
    let (router, doc) = assemble(modules).split_for_parts();
    let doc = finish(doc);

    let mut router = router
        .merge(readiness.router())
        .fallback(mw::not_found)
        .method_not_allowed_fallback(mw::method_not_allowed);
    if settings.serve_contract {
        router = router.merge(contract_routes(&doc));
    }

    let timeout = TimeoutSettings {
        timeout: settings.request_timeout,
        skip: Arc::from(settings.no_deadline.clone()),
    };
    let context = ContextSettings {
        trust_proxy_hops: settings.trust_proxy_hops,
    };
    let router = router
        .layer(DefaultBodyLimit::max(settings.body_limit))
        .layer(axum::middleware::from_fn_with_state(
            timeout,
            mw::request_timeout,
        ))
        .layer(CatchPanicLayer::custom(mw::panic_response))
        .layer(ServiceBuilder::new().option_layer(mw::cors(&settings.cors_allowed_origins)))
        .layer(axum::middleware::from_fn(mw::access_log))
        .layer(axum::middleware::from_fn_with_state(
            context,
            request_context,
        ));
    (router, doc)
}

/// The Stoplight Elements page served at `/docs`, reading `/openapi.json`.
const DOCS_HTML: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>API Reference</title>
    <link rel="stylesheet" href="https://unpkg.com/@stoplight/elements@8.4.2/styles.min.css" />
    <script src="https://unpkg.com/@stoplight/elements@8.4.2/web-components.min.js"></script>
  </head>
  <body style="height: 100vh">
    <elements-api apiDescriptionUrl="/openapi.json" router="hash" layout="sidebar"></elements-api>
  </body>
</html>
"#;

/// `/openapi.json`, `/openapi.yaml` and the `/docs` page.
fn contract_routes(doc: &OpenApi) -> Router {
    let json = doc.to_json().unwrap_or_default();
    let yaml = openapi::to_yaml(doc).unwrap_or_default();
    Router::new()
        .route(
            "/docs",
            get(|| async {
                (
                    [(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("text/html; charset=utf-8"),
                    )],
                    DOCS_HTML,
                )
                    .into_response()
            }),
        )
        .route(
            "/openapi.json",
            get(move || {
                let body = json.clone();
                async move {
                    (
                        [(
                            header::CONTENT_TYPE,
                            HeaderValue::from_static("application/json"),
                        )],
                        body,
                    )
                        .into_response()
                }
            }),
        )
        .route(
            "/openapi.yaml",
            get(move || {
                let body = yaml.clone();
                async move {
                    (
                        [(
                            header::CONTENT_TYPE,
                            HeaderValue::from_static("application/yaml"),
                        )],
                        body,
                    )
                        .into_response()
                }
            }),
        )
}

#[cfg(test)]
mod tests {
    use axum::http::Request;

    use super::{HttpSettings, build, document};
    use crate::Readiness;
    use crate::testutil::*;

    #[tokio::test]
    async fn empty_app() {
        let (app, doc) = build(&settings(), vec![], &Readiness::default());
        assert_eq!(call(&app, get_req("/healthz")).await.status(), 200);
        assert_eq!(call(&app, get_req("/readyz")).await.status(), 200);
        let (status, _, body) = json_of(call(&app, get_req("/v1/ping")).await).await;
        assert_eq!(status, 404);
        assert_eq!(body["code"], "NOT_FOUND");
        assert!(doc.paths.paths.contains_key("/healthz"));
        assert!(
            !doc.paths.paths.contains_key("/readyz"),
            "/readyz is outside the contract"
        );
    }

    #[tokio::test]
    async fn modules_under_v1() {
        let (app, doc) = build(&settings(), vec![module()], &Readiness::default());
        assert_eq!(call(&app, get_req("/v1/ping")).await.status(), 200);
        assert_eq!(call(&app, get_req("/ping")).await.status(), 404);
        // The document (no operation_id on the test routes, so only the paths are checked).
        let paths: Vec<&String> = doc.paths.paths.keys().collect();
        assert!(paths.iter().any(|p| p.as_str() == "/healthz"));
        let alone = document(vec![module()]);
        assert!(alone.paths.paths.contains_key("/healthz"));
        // The contract routes serve the same document.
        let (status, _, body) = json_of(call(&app, get_req("/openapi.json")).await).await;
        assert_eq!(status, 200);
        assert_eq!(body["info"]["title"], "API");
        assert_eq!(
            body["openapi"].as_str().map(|v| v.starts_with("3.1")),
            Some(true)
        );
        let res = call(&app, get_req("/openapi.yaml")).await;
        assert_eq!(res.headers()["content-type"], "application/yaml");
        let res = call(&app, get_req("/docs")).await;
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
    }

    #[tokio::test]
    async fn contract_hidden_in_production() {
        let mut s: HttpSettings = settings();
        s.serve_contract = false;
        let app = build(&s, vec![module()], &Readiness::default()).0;
        for p in ["/openapi.json", "/openapi.yaml"] {
            let (status, _, body) = json_of(call(&app, get_req(p)).await).await;
            assert_eq!(status, 404, "{p}");
            assert_eq!(body["code"], "NOT_FOUND");
        }
        let _ = Request::builder();
    }
}
