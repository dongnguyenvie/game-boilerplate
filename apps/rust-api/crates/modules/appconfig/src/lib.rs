//! `rb_mod_appconfig`: the reference module: the public reads `appStatus`,
//! `legalDocumentVersions` and `legalDocument`, and the [`LegalProvider`] other modules consume
//! through `rb_mod_appconfig_port`, with the staff operations (app settings, legal documents).
//!
//! Layout every module follows:
//! - [`domain`]: entities and rules, no IO.
//! - [`app`]: one use case per file; the traits it needs (the repository) are declared in
//!   `app::ports`, so the use cases never see sqlx.
//! - [`infra`]: the sqlx repository that implements those traits.
//! - [`http`]: one file per operation (handler, query / path / response DTOs), plus the router.
//!
//! `AppConfigModule::new` only wires structs: no query, no dial (the offline build of
//! `rb_bin_cli openapi` calls it).

pub mod app;
pub mod domain;
pub mod http;
pub mod infra;

use std::sync::Arc;

use rb_kernel_platform::{Deps, Module, ModuleRouter};

pub use crate::app::LegalProvider;
use crate::app::{Audit, UseCases};

/// The module name: the tag of its operations.
pub const NAME: &str = "appconfig";

/// The use cases on the shared components.
fn build_cases(deps: &Deps, audit: Arc<dyn Audit>) -> Arc<UseCases> {
    Arc::new(UseCases::new(
        Arc::new(infra::PgStore),
        deps.db.clone(),
        deps.cache.clone(),
        deps.clock.clone(),
        audit,
        deps.guards.clone(),
    ))
}

/// The provider alone, for an adapter built away from the module list (the auth consumers):
/// its own build of the use cases, which only wire structs and hold no state, so an adapter
/// never builds a second appconfig module.
pub fn legal_provider(deps: &Deps, audit: Arc<dyn Audit>) -> Arc<LegalProvider> {
    Arc::new(LegalProvider::new(build_cases(deps, audit)))
}

/// The appconfig module, built once at boot by `rb_app::modules::appconfig`.
pub struct AppConfigModule {
    cases: Arc<UseCases>,
}

impl AppConfigModule {
    /// Wires the repository and the use cases on the shared components; `audit` records the
    /// staff actions (the adapter of the admin module's `AuditProvider`).
    pub fn new(deps: &Deps, audit: Arc<dyn Audit>) -> Self {
        Self {
            cases: build_cases(deps, audit),
        }
    }

    /// The provider other modules consume through the port crate.
    pub fn legal(&self) -> Arc<LegalProvider> {
        Arc::new(LegalProvider::new(self.cases.clone()))
    }
}

impl Module for AppConfigModule {
    fn name(&self) -> &'static str {
        NAME
    }

    fn router(&self) -> ModuleRouter {
        http::router(self.cases.clone())
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    // Fakes of the unit and HTTP tests: a repository in memory, a lazy pool nothing queries, a
    // memory cache and a fixed clock. Integration tests of `PgStore` use `TEST_DATABASE_URL`.

    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use chrono::{DateTime, TimeZone, Utc};
    use rb_infra_cache::memory::MemoryCache;
    use rb_kernel_core::FixedClock;
    use rb_kernel_core::enums::{LegalDocumentType, Locale};
    use rb_kernel_db::{Conn, Db, DbError, DbOptions};

    use crate::app::{Audit, Repository, UseCases};
    use crate::domain::{LegalDocument, Settings};

    pub(crate) fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    pub(crate) fn base_settings() -> Settings {
        Settings {
            min_version_ios: None,
            min_version_android: None,
            latest_version_ios: None,
            latest_version_android: None,
            store_url_ios: None,
            store_url_android: None,
            maintenance_enabled: false,
            maintenance_message_en: None,
            maintenance_message_vi: None,
            maintenance_ends_at: None,
            updated_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
        }
    }

    pub(crate) fn doc(
        t: LegalDocumentType,
        locale: Locale,
        version: &str,
        published: &str,
    ) -> LegalDocument {
        LegalDocument {
            id: format!("{}-{}-{version}", t.as_str(), locale.as_str()),
            doc_type: t,
            locale,
            version: version.to_owned(),
            content: format!("{} {version} in {}", t.as_str(), locale.as_str()),
            published_at: at(published),
        }
    }

    #[derive(Default)]
    pub(crate) struct FakeRepo {
        pub(crate) settings: Mutex<Option<Settings>>,
        pub(crate) docs: Mutex<Vec<LegalDocument>>,
        pub(crate) config_reads: AtomicUsize,
        pub(crate) legal_reads: AtomicUsize,
    }

    impl FakeRepo {
        pub(crate) fn with(settings: Settings, docs: Vec<LegalDocument>) -> Arc<Self> {
            Arc::new(Self {
                settings: Mutex::new(Some(settings)),
                docs: Mutex::new(docs),
                ..Self::default()
            })
        }
    }

    /// An audit that writes nothing.
    pub(crate) struct NoAudit;

    #[async_trait]
    impl Audit for NoAudit {
        async fn record(
            &self,
            _tx: &mut rb_kernel_db::Tx<'_>,
            _action: rb_mod_admin_port::StaffAction,
        ) -> Result<(), rb_kernel_core::AppError> {
            Ok(())
        }
    }

    #[async_trait]
    impl Repository for FakeRepo {
        async fn get_or_create_config(&self, _conn: Conn<'_>) -> Result<Settings, DbError> {
            self.config_reads.fetch_add(1, Ordering::SeqCst);
            let mut s = self.settings.lock().unwrap();
            Ok(s.get_or_insert_with(base_settings).clone())
        }

        async fn latest_legal(
            &self,
            _conn: Conn<'_>,
            doc_type: LegalDocumentType,
            locale: Locale,
        ) -> Result<Option<LegalDocument>, DbError> {
            self.legal_reads.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .docs
                .lock()
                .unwrap()
                .iter()
                .filter(|d| d.doc_type == doc_type && d.locale == locale)
                .max_by_key(|d| d.published_at)
                .cloned())
        }

        async fn save_config(
            &self,
            _conn: Conn<'_>,
            _changes: &crate::domain::SettingsChanges,
            _actor_id: &str,
        ) -> Result<Settings, DbError> {
            unimplemented!(
                "the fake repository is read-only: admin writes are tested over SQL in crates/app/tests/admin_http.rs"
            )
        }

        async fn create_legal(
            &self,
            _conn: Conn<'_>,
            _doc: &LegalDocument,
            _actor_id: &str,
        ) -> Result<(), DbError> {
            unimplemented!(
                "the fake repository is read-only: admin writes are tested over SQL in crates/app/tests/admin_http.rs"
            )
        }
    }

    /// A pool that never connects: the fake repository ignores the connection.
    pub(crate) fn lazy_db() -> Db {
        Db::connect_lazy(&DbOptions::new("postgres://u:p@127.0.0.1:1/none")).expect("lazy pool")
    }

    pub(crate) fn clock(now: &str) -> Arc<FixedClock> {
        Arc::new(FixedClock::new(at(now)))
    }

    pub(crate) fn use_cases(repo: Arc<FakeRepo>, clock: Arc<FixedClock>) -> Arc<UseCases> {
        Arc::new(UseCases::new(
            repo,
            lazy_db(),
            Arc::new(MemoryCache::new(100)),
            clock,
            Arc::new(NoAudit),
            Arc::new(rb_kernel_http::Guards::new()),
        ))
    }

    /// Use cases on a repository holding `docs`, the clock at 2026-06-01.
    pub(crate) fn cases(repo: Arc<FakeRepo>) -> Arc<UseCases> {
        use_cases(repo, clock("2026-06-01T00:00:00Z"))
    }

    /// The database of the integration tests, when the run has one.
    pub(crate) fn database_url() -> Option<String> {
        std::env::var("TEST_DATABASE_URL")
            .ok()
            .filter(|u| !u.is_empty())
    }

    /// GETs `path` on the module router (under `/v1`, as `rb_app` nests it) and returns the status
    /// and the JSON body.
    pub(crate) async fn get_json(
        cases: Arc<UseCases>,
        path: &str,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        use tower::ServiceExt;
        let (router, _) = rb_kernel_http::OpenApiRouter::new()
            .nest("/v1", crate::http::router(cases))
            .split_for_parts();
        let res = router
            .oneshot(
                axum::http::Request::builder()
                    .uri(path)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    use crate::testutil::cases;

    #[tokio::test]
    async fn router_operations() {
        let (_, doc) = rb_kernel_http::OpenApiRouter::new()
            .nest("/v1", crate::http::router(cases(Default::default())))
            .split_for_parts();
        let v: Value = serde_json::to_value(&doc).unwrap();
        let mut ops = Vec::new();
        for (path, item) in v["paths"].as_object().unwrap() {
            for (method, op) in item.as_object().unwrap() {
                let tag = if path.starts_with("/v1/admin") {
                    "admin-appconfig"
                } else {
                    "appconfig"
                };
                assert_eq!(op["tags"], serde_json::json!([tag]), "{path}");
                ops.push((
                    method.clone(),
                    path.clone(),
                    op["operationId"].as_str().unwrap().to_owned(),
                ));
            }
        }
        ops.sort();
        let mut expected = vec![
            (
                "get".to_owned(),
                "/v1/admin/app-config".to_owned(),
                "adminAppConfig".to_owned(),
            ),
            (
                "get".to_owned(),
                "/v1/admin/legal-documents/{type}".to_owned(),
                "adminLegalDocument".to_owned(),
            ),
            (
                "patch".to_owned(),
                "/v1/admin/app-config".to_owned(),
                "adminUpdateAppConfig".to_owned(),
            ),
            (
                "post".to_owned(),
                "/v1/admin/legal-documents".to_owned(),
                "adminPublishLegalDocument".to_owned(),
            ),
            (
                "get".to_owned(),
                "/v1/app/status".to_owned(),
                "appStatus".to_owned(),
            ),
            (
                "get".to_owned(),
                "/v1/legal-documents".to_owned(),
                "legalDocumentVersions".to_owned(),
            ),
            (
                "get".to_owned(),
                "/v1/legal-documents/{type}".to_owned(),
                "legalDocument".to_owned(),
            ),
        ];
        expected.sort();
        assert_eq!(ops, expected);
        // The same routes answer.
        let (router, _) = rb_kernel_http::OpenApiRouter::new()
            .nest("/v1", crate::http::router(cases(Default::default())))
            .split_for_parts();
        let res = router
            .oneshot(
                Request::builder()
                    .uri("/v1/app/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
    }
}
