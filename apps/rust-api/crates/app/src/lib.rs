//! `rb_app`: the wiring of the Rust API.
//!
//! - [`drivers`]: [`Runtime`], the [`Deps`](rb_kernel_platform::Deps) built from config with the
//!   driver of each component (`CACHE_DRIVER`, `PUBSUB_DRIVER`, `QUEUE_DRIVER`, `SMS_PROVIDER`),
//!   plus what the process owns and closes; [`Runtime::offline`] is the build of
//!   `rb_bin_cli openapi`: memory and log drivers, a lazy pool, nothing dialled.
//! - [`modules`]: the module list in dependency order, one registration file per module
//!   (`modules/<m>.rs`) and one line per module in the list.
//! - [`adapters`]: the adapters from a provider module's port to a consumer's trait.
//! - [`deploy`]: the process role (`--worker`, `DEPLOY_MODE`) and the deploy refusals.
//! - [`run()`]: HTTP, the queue workers, the events relay and the schedules under one shutdown in
//!   the shutdown steps.
//! - [`document`]: the contract, built offline.
//! - [`seed()`]: every module's seeder, in module order.

pub mod adapters;
pub mod deploy;
pub mod drivers;
mod error;
pub mod modules;
mod observe;
mod ready;
mod run;
#[cfg(test)]
pub(crate) mod testutil;

pub use deploy::{Role, check_deploy, worker_flag};
pub use drivers::Runtime;
pub use error::AppRunError;
pub use observe::{ObservabilityGuard, init_observability};
pub use run::{BLOCKING_GRACE, block_on, run};

/// The staff password floor, for the first admin `rb_bin_cli seed` writes (a bin depends on no
/// module).
pub use rb_mod_admin::domain::PASSWORD_MIN_LENGTH as ADMIN_PASSWORD_MIN_LENGTH;

use rb_kernel_config::{Config, Vars};

/// The config of the offline commands: the defaults of `.env.example`, whatever the environment
/// says, so the contract never depends on the machine that prints it.
pub fn offline_config() -> Result<Config, AppRunError> {
    let none: [(&str, &str); 0] = [];
    Config::from_vars(&Vars::from_pairs(none)).map_err(|e| AppRunError::Build(e.to_string()))
}

/// The OpenAPI document of every module, built on the offline runtime: no database, no network
/// (`rb_bin_cli openapi`).
pub fn document() -> Result<utoipa::openapi::OpenApi, AppRunError> {
    let rt = Runtime::offline(offline_config()?)?;
    let routers = modules::build(&rt.deps)?
        .iter()
        .map(|m| m.router())
        .collect();
    Ok(rb_kernel_http::router::document(routers))
}

/// Runs the seeder of every module in module order (`rb_bin_cli seed`). Needs the database.
pub async fn seed(cfg: Config) -> Result<(), AppRunError> {
    let rt = Runtime::build(cfg).await?;
    let mods = modules::build(&rt.deps)?;
    modules::check_mail_templates(&mods, rt.deps.mail.renderer())?;
    let mut result = Ok(());
    for m in &mods {
        tracing::info!(module = m.name(), "seed");
        if let Err(e) = m.seed().await {
            result = Err(AppRunError::Seed {
                module: m.name(),
                reason: e.to_string(),
            });
            break;
        }
    }
    drop(mods);
    rt.close(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
        .await;
    result
}

#[cfg(test)]
mod tests {
    use crate::testutil::*;

    #[tokio::test]
    async fn document_offline() {
        // No DATABASE_URL reachable, no network: the document still builds.
        let doc = super::document().unwrap();
        let paths: Vec<&String> = doc.paths.paths.keys().collect();
        assert!(paths.iter().any(|p| p.as_str() == "/healthz"), "{paths:?}");
        // `/readyz` is a plain route outside the contract (kernel/http health.rs).
        assert!(!paths.iter().any(|p| p.as_str() == "/readyz"), "{paths:?}");
        assert!(
            paths.iter().any(|p| p.as_str() == "/v1/app/status"),
            "{paths:?}"
        );
        assert!(!doc.info.title.is_empty());
    }

    const CHILD: &str = "RB_APP_TEST_CHILD";

    /// Runs the assertion in a child test process that has hostile variables in its environment
    /// (no `unsafe` env writes in a test binary).
    #[test]
    fn offline_config_ignores_env() {
        if std::env::var(CHILD).is_ok() {
            let offline = super::offline_config().unwrap();
            let defaults = cfg(&[]);
            assert_eq!(offline.http.port, 7001);
            assert_eq!(offline.http.port, defaults.http.port);
            assert_eq!(offline.drivers.deploy_mode, defaults.drivers.deploy_mode);
            assert_eq!(offline.drivers.queue, defaults.drivers.queue);
            assert_eq!(
                offline.limits.shutdown_timeout,
                defaults.limits.shutdown_timeout
            );
            assert!(!offline.is_production());
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::offline_config_ignores_env",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("PORT", "9999")
            .env("APP_ENV", "production")
            .env("NODE_ENV", "production")
            .env("DEPLOY_MODE", "cluster")
            .env("QUEUE_DRIVER", "redis")
            .env("DATABASE_URL", "not a url")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "child failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
    }
}
