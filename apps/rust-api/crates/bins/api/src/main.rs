//! `rb_bin_api`: the HTTP API, plus the queue workers, the events relay and the schedules unless
//! `--worker=false`.
//!
//! `rb_bin_api [--worker[=true|false]]`; `--worker` defaults to `JOBS_WORKERS`. `DEPLOY_MODE=single`
//! runs one replica with the workers on; `DEPLOY_MODE=cluster` runs any number of
//! `--worker=false` replicas plus `rb_bin_worker` on the redis drivers.

use anyhow::Context;

fn main() -> anyhow::Result<()> {
    // not `#[tokio::main]`: the runtime stops within rb_app::BLOCKING_GRACE
    rb_app::block_on(serve()).context("runtime")?
}

async fn serve() -> anyhow::Result<()> {
    let cfg = rb_kernel_config::Config::load().context("config")?;
    let _guard = rb_app::init_observability(&cfg)?;
    let worker = rb_app::worker_flag(std::env::args().skip(1), cfg.drivers.jobs_workers)?;
    rb_app::run(cfg, rb_app::Role::api(worker)).await?;
    Ok(())
}
