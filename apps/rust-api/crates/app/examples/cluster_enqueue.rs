//! Enqueues one job from outside the worker, for the cluster smoke test (
//! `scripts/cluster-smoke.sh`): the same config and redis queue as `rb_bin_api --worker=false`.
//!
//! Enqueues `housekeeping.events-outbox-sweep`, the events sweep every worker registers (no
//! payload), and prints the job id. The worker logs `events: outbox sweep` when it runs it.
//!
//! `cargo run -q -p rb_app --example cluster_enqueue` with the cluster environment set.

use rb_app::Runtime;
use rb_infra_events::JOB_SWEEP;
use rb_infra_queue::{EnqueueOptions, QueueExt};
use rb_kernel_config::Config;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = Config::load()?;
    let rt = Runtime::build(cfg).await?;
    let id = rt
        .deps
        .jobs
        .enqueue_json(
            JOB_SWEEP,
            &serde_json::Value::Null,
            EnqueueOptions::default(),
        )
        .await?;
    println!("enqueued {JOB_SWEEP} id={id}");
    Ok(())
}
