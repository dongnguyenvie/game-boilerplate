//! `rb_bin_worker`: the queue workers, the events relay and the schedules, no HTTP
//! (`DEPLOY_MODE=cluster`).

use anyhow::Context;

fn main() -> anyhow::Result<()> {
    // not `#[tokio::main]`: the runtime stops within rb_app::BLOCKING_GRACE
    rb_app::block_on(serve()).context("runtime")?
}

async fn serve() -> anyhow::Result<()> {
    let cfg = rb_kernel_config::Config::load().context("config")?;
    let _guard = rb_app::init_observability(&cfg)?;
    if cfg.drivers.queue == rb_kernel_config::Driver::Memory {
        tracing::warn!(
            "QUEUE_DRIVER=memory: this worker only runs jobs enqueued in its own process; use QUEUE_DRIVER=redis with DEPLOY_MODE=cluster"
        );
    }
    rb_app::run(cfg, rb_app::Role::worker()).await?;
    Ok(())
}
