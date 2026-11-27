//! The probes, outside `/v1`: `/healthz` is liveness and in the contract
//! (operation `healthz`, tag `health`); `/readyz` is readiness, a plain route outside the contract:
//! 200 when every [`ReadyCheck`] answers within a second, 503 otherwise and from the moment the
//! shutdown starts.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rb_kernel_core::{AppError, codes};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::quiet_problem_response;
use crate::extract::Json;

// The liveness body (a plain comment: the component has no description).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = HealthOutputBody)]
pub struct HealthzResponse {
    /// Always ok while the process serves requests
    #[schema(examples("ok"))]
    pub status: String,
}

/// Liveness probe.
#[utoipa::path(
    get,
    path = "/healthz",
    operation_id = "healthz",
    tag = "health",
    summary = "Liveness probe",
    responses((status = 200, description = "OK", body = HealthzResponse))
)]
pub async fn healthz() -> Json<HealthzResponse> {
    Json(HealthzResponse {
        status: "ok".to_owned(),
    })
}

/// What one ping returns: `Err` with the reason when the dependency does not answer.
pub type CheckFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// A dependency `/readyz` pings (the database, the cache); `rb_app` adapts each component to it.
pub trait ReadyCheck: Send + Sync {
    /// Name in the log line (`database`, `cache`).
    fn name(&self) -> &'static str;
    /// One ping; a cache miss is an answer, only an error is not ready.
    fn ping(&self) -> CheckFuture<'_>;
}

/// Bound of each ping.
const READY_CHECK_TIMEOUT: Duration = Duration::from_secs(1);

/// The readiness state: the checks and the shutdown flag. Cheap to clone.
#[derive(Clone, Default)]
pub struct Readiness {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    stopping: AtomicBool,
    checks: Vec<Arc<dyn ReadyCheck>>,
}

impl std::fmt::Debug for Readiness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Readiness")
            .field("stopping", &self.is_stopping())
            .field(
                "checks",
                &self
                    .inner
                    .checks
                    .iter()
                    .map(|c| c.name())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl Readiness {
    /// Readiness over `checks` (none: ready while not stopping).
    pub fn new(checks: Vec<Arc<dyn ReadyCheck>>) -> Self {
        Self {
            inner: Arc::new(Inner {
                stopping: AtomicBool::new(false),
                checks,
            }),
        }
    }

    /// Turns the probe to 503 for good (the first step of the shutdown).
    pub fn stop(&self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
    }

    /// Whether the shutdown has started.
    pub fn is_stopping(&self) -> bool {
        self.inner.stopping.load(Ordering::SeqCst)
    }

    /// Pings every check, each within a second; the failures joined.
    pub async fn check(&self) -> Result<(), String> {
        let mut errs = Vec::new();
        for c in &self.inner.checks {
            match tokio::time::timeout(READY_CHECK_TIMEOUT, c.ping()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => errs.push(format!("{}: {e}", c.name())),
                Err(_) => errs.push(format!("{}: no answer within 1s", c.name())),
            }
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }

    /// `GET /readyz`.
    pub(crate) fn router(&self) -> Router {
        Router::new()
            .route("/readyz", get(readyz))
            .with_state(self.clone())
    }
}

async fn readyz(State(rd): State<Readiness>) -> Response {
    if rd.is_stopping() {
        return quiet_problem_response(&AppError::new(
            503,
            codes::TEMPORARILY_UNAVAILABLE,
            "shutting down",
        ));
    }
    if let Err(err) = rd.check().await {
        tracing::warn!(err = %err, "not ready");
        return quiet_problem_response(&AppError::new(
            503,
            codes::TEMPORARILY_UNAVAILABLE,
            "not ready",
        ));
    }
    Json(HealthzResponse {
        status: "ok".to_owned(),
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::{CheckFuture, Readiness, ReadyCheck};
    use crate::testutil::*;

    struct Check {
        name: &'static str,
        ok: Arc<AtomicBool>,
        hang: bool,
    }

    impl ReadyCheck for Check {
        fn name(&self) -> &'static str {
            self.name
        }
        fn ping(&self) -> CheckFuture<'_> {
            Box::pin(async move {
                if self.hang {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                if self.ok.load(Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err("down".to_owned())
                }
            })
        }
    }

    fn check(name: &'static str, ok: bool, hang: bool) -> (Arc<dyn ReadyCheck>, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(ok));
        (
            Arc::new(Check {
                name,
                ok: flag.clone(),
                hang,
            }),
            flag,
        )
    }

    #[tokio::test]
    async fn healthz_ok() {
        let (status, _, body) = json_of(call(&app(), get_req("/healthz")).await).await;
        assert_eq!(status, 200);
        assert_eq!(body, serde_json::json!({ "status": "ok" }));
    }

    #[tokio::test(start_paused = true)]
    async fn readyz_checks() {
        let (db, db_ok) = check("database", true, false);
        let (cache, _) = check("cache", true, false);
        let rd = Readiness::new(vec![db, cache]);
        let app = app_with(&settings(), &rd);
        let (status, _, body) = json_of(call(&app, get_req("/readyz")).await).await;
        assert_eq!((status.as_u16(), &body["status"]), (200, &"ok".into()));

        db_ok.store(false, Ordering::SeqCst);
        let (status, h, body) = json_of(call(&app, get_req("/readyz")).await).await;
        assert_eq!(status, 503);
        assert_eq!(h["content-type"], "application/problem+json");
        assert_eq!(body["code"], "TEMPORARILY_UNAVAILABLE");
        assert_eq!(rd.check().await.unwrap_err(), "database: down");

        // A check slower than a second is not ready either.
        let (slow, _) = check("cache", true, true);
        let rd = Readiness::new(vec![slow]);
        let err = rd.check().await.unwrap_err();
        assert!(err.contains("cache") && err.contains("1s"), "{err}");
        let app = app_with(&settings(), &rd);
        assert_eq!(call(&app, get_req("/readyz")).await.status(), 503);
    }

    #[tokio::test]
    async fn readyz_stopping() {
        let rd = Readiness::default();
        let app = app_with(&settings(), &rd);
        assert_eq!(call(&app, get_req("/readyz")).await.status(), 200);
        rd.stop();
        assert!(rd.is_stopping());
        let (status, _, body) = json_of(call(&app, get_req("/readyz")).await).await;
        assert_eq!(status, 503);
        assert_eq!(body["detail"], "shutting down");
        // Liveness stays up.
        assert_eq!(call(&app, get_req("/healthz")).await.status(), 200);
    }
}
