//! `rb_bin_cli`: the tooling subcommands.
//!
//! - `openapi`: prints the OpenAPI 3.1 document of every module as YAML. The app is built on the
//!   offline runtime (memory drivers, lazy pool): no database, no network (`pnpm --filter rust-api
//!   openapi` writes it to `openapi.yaml`).
//! - `migrate up|status|new`: the sqlx migrations of `apps/rust-api/migrations`:
//!   `pnpm --filter rust-api db:migrate` / `db:new <module>_<what>`.
//! - `seed`: the reference data every environment needs (placeholder legal documents, the default
//!   app config row, the first admin from `ADMIN_EMAIL` / `ADMIN_PASSWORD`), then every module's
//!   seeder in module order; idempotent (`pnpm --filter rust-api seed`).

mod migrate;
mod seed;

use std::io::Write;

use anyhow::Context;

const USAGE: &str = "usage: rb_bin_cli <command>\n\ncommands:\n  openapi                      print the OpenAPI document (YAML)\n  migrate up                   run every pending migration\n  migrate status               list every migration and its state\n  migrate new <module>_<what>  write migrations/<UTC timestamp>_<module>_<what>.sql\n  seed                         write the reference data, run every module's seeder";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    match (arg(0), arg(1)) {
        ("openapi", _) => openapi(),
        ("migrate", "up") => migrate::up(&config()?).await,
        ("migrate", "status") => migrate::status(&config()?).await,
        ("migrate", "new") => migrate::new(arg(2)),
        ("seed", _) => seed().await,
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn config() -> anyhow::Result<rb_kernel_config::Config> {
    rb_kernel_config::Config::load().context("config")
}

fn openapi() -> anyhow::Result<()> {
    let doc = rb_app::document()?;
    let yaml =
        rb_kernel_http::openapi::to_yaml(&doc).map_err(|e| anyhow::anyhow!("openapi: {e}"))?;
    std::io::stdout().lock().write_all(yaml.as_bytes())?;
    Ok(())
}

async fn seed() -> anyhow::Result<()> {
    let cfg = config()?;
    let _guard = rb_app::init_observability(&cfg)?;
    seed::reference(&cfg).await?;
    rb_app::seed(cfg).await?;
    Ok(())
}
