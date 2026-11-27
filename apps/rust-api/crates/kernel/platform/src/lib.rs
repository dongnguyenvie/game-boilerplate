//! `rb_kernel_platform`: what a module receives.
//!
//! - [`Deps`]: the config, the clock, the database and one `Arc<dyn Trait>` per component,
//!   passed explicitly: no service locator, no `static` state. `rb_app` builds it from config
//!   with the driver of each component; a module keeps the fields it needs in its own structs
//!   and never names a driver type.
//! - [`Module`]: what `rb_app` needs from `modules/<m>`: its routes and contract
//!   ([`Module::router`], [`Module::openapi`]), its job handlers, schedules and event listeners
//!   ([`Module::jobs`]) and its seeder ([`Module::seed`]).
//!
//! A module's constructor is `new(deps: &Deps, providers: Providers) -> Self`, where `Providers`
//! is a plain struct of `Arc<dyn ConsumerTrait>` with non-optional fields: a provider the
//! wiring forgets is a compile error, never a runtime `None`.
//!
//! In the offline build (`rb_bin_cli openapi`) every component is a memory or log driver and the
//! pool is lazy: a module's `new` and `router` must not query, enqueue or dial anything.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use rb_kernel_config::Config;
use rb_kernel_core::{AppError, Clock};
use rb_kernel_db::Db;

pub use rb_infra_events::Router as EventRouter;
pub use rb_infra_queue::{JobRegistry, QueueError};
pub use rb_kernel_http::ModuleRouter;

/// The dependencies of every module. Cheap to clone (every field is an `Arc` or a pool handle).
#[derive(Clone)]
pub struct Deps {
    /// The whole environment, read once at boot.
    pub config: Arc<Config>,
    /// The Postgres pool (lazy: built without connecting).
    pub db: Db,
    pub clock: Arc<dyn Clock>,
    pub cache: Arc<dyn rb_infra_cache::Cache>,
    /// Realtime fan-out only; domain events go through [`Deps::events`].
    pub pubsub: Arc<dyn rb_infra_pubsub::PubSub>,
    /// Publishes domain events into the outbox on the caller's transaction; listeners
    /// register in [`Module::jobs`].
    pub events: Arc<dyn rb_infra_events::Publisher>,
    /// Enqueues background jobs.
    pub jobs: Arc<dyn rb_infra_queue::Queue>,
    pub ratelimit: Arc<dyn rb_infra_ratelimit::Limiter>,
    pub tokens: Arc<dyn rb_infra_security::TokenProvider>,
    /// Password hashing, bounded per process.
    pub hasher: Arc<dyn rb_infra_security::PasswordHashing>,
    pub cipher: Arc<dyn rb_infra_security::Cipher>,
    pub storage: Arc<dyn rb_infra_storage::ObjectStore>,
    /// The raw mailer (one message).
    pub mailer: Arc<dyn rb_infra_mailer::Mailer>,
    /// Renders a template of `packages/email` and sends it through [`Deps::mailer`].
    pub mail: Arc<rb_infra_mailer::TemplatedMailer>,
    pub sms: Arc<dyn rb_infra_sms::Sender>,
    pub audit: Arc<dyn rb_infra_audit::AuditWriter>,
    pub analytics: Arc<dyn rb_infra_observability::Analytics>,
    /// The member and staff validators of the `MemberAuth` / `AdminAuth` extractors, bound late:
    /// auth binds the member one, admin the staff one.
    pub guards: Arc<rb_kernel_http::Guards>,
}

impl std::fmt::Debug for Deps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deps")
            .field("app_env", &self.config.app.app_env)
            .finish_non_exhaustive()
    }
}

/// What [`Module::seed`] returns.
pub type SeedFuture<'a> = Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'a>>;

/// What `rb_app` needs from `modules/<m>`. Built once at boot by its
/// registration file `rb_app::modules::<m>`.
pub trait Module: Send + Sync {
    /// The module name (`appconfig`, `auth`): the tag of its operations and its job lane.
    fn name(&self) -> &'static str;

    /// The module's routes and their contract, its state applied; `rb_app` nests them under `/v1`.
    fn router(&self) -> ModuleRouter;

    /// Binds the module's job handlers, schedules and event listeners. `outbox` routes a listener
    /// to the relay: pass it to `rb_infra_events::listen`.
    fn jobs(&self, _jobs: &mut JobRegistry, _outbox: &dyn EventRouter) -> Result<(), QueueError> {
        Ok(())
    }

    /// The module's part of the contract alone (its paths and schemas, not nested under `/v1`).
    fn openapi(&self) -> utoipa::openapi::OpenApi {
        let (_, doc) = self.router().split_for_parts();
        doc
    }

    /// The mail templates of `packages/email` the module sends: the boot refuses a build whose
    /// embedded export lacks one.
    fn mail_templates(&self) -> &'static [&'static str] {
        &[]
    }

    /// Writes the module's reference data (`rb_bin_cli seed`); idempotent. Most modules have none.
    fn seed(&self) -> SeedFuture<'_> {
        Box::pin(async { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rb_kernel_http::{OpenApiRouter, routes};

    /// A route the test module serves, to give its router one path.
    #[utoipa::path(get, path = "/ping", responses((status = 200, description = "pong")))]
    async fn ping() -> &'static str {
        "pong"
    }

    /// A module that overrides only the required methods, so the defaults are what runs.
    struct Bare;

    impl Module for Bare {
        fn name(&self) -> &'static str {
            "bare"
        }

        fn router(&self) -> ModuleRouter {
            OpenApiRouter::new().routes(routes!(ping))
        }
    }

    struct NoRoutes;

    impl EventRouter for NoRoutes {
        fn route(&self, _lane: &str, _topic: &str) {
            panic!("a default `jobs` must not route any listener");
        }
    }

    #[test]
    fn openapi_matches_router() {
        let module = Bare;
        let (_, from_router) = module.router().split_for_parts();
        let doc = module.openapi();
        let paths: Vec<_> = doc.paths.paths.keys().cloned().collect();
        assert_eq!(paths, vec!["/ping".to_owned()]);
        assert_eq!(
            paths,
            from_router.paths.paths.keys().cloned().collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn module_defaults_are_noops() {
        let module = Bare;
        let mut jobs = JobRegistry::new();
        module
            .jobs(&mut jobs, &NoRoutes)
            .expect("default jobs succeeds");
        let shown = format!("{jobs:?}");
        assert!(shown.contains("handlers: []"), "{shown}");
        assert!(shown.contains("schedules: []"), "{shown}");
        module.seed().await.expect("default seed succeeds");
    }
}
