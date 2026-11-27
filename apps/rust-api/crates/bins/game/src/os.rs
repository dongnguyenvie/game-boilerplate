//! Shard thread setup: core pinning, timer slack, FIFO priority (all opt-in except timer slack);
//! io thread priority on macOS.

use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct OsHooks {
    pub pin_cores: bool,
    pub sched_fifo: bool,
    /// Cores taken by the io and side runtimes and the main thread; shards pin after them.
    pub reserved: usize,
}

pub fn thread_start_hook(
    cfg: OsHooks,
    cores: Arc<Vec<core_affinity::CoreId>>,
) -> Box<dyn FnOnce(u16) + Send> {
    Box::new(move |shard| {
        if cfg.pin_cores && !cores.is_empty() {
            let core = cores[(cfg.reserved + usize::from(shard)) % cores.len()];
            if !core_affinity::set_for_current(core) {
                tracing::warn!(shard, core = core.id, "core pinning failed");
            }
        }
        #[cfg(target_os = "linux")]
        if let Err(e) = nix::sys::prctl::set_timerslack(1) {
            tracing::warn!(shard, error = %e, "timerslack not set");
        }
        // macOS coalesces the wake-up of a default-priority thread by milliseconds (tick lateness
        // p50 2-4 ms with one room, docs/performance.md); the top normal priority is its timer slack.
        #[cfg(target_os = "macos")]
        if let Err(e) =
            thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max)
        {
            tracing::warn!(shard, error = ?e, "thread priority not set");
        }
        if cfg.sched_fifo {
            fifo(shard);
        }
    })
}

/// Each io runtime worker. The io threads run the session writers that drain what the shard
/// publishes (an outbox holds 4 frames, about 67 ms at 60 Hz). On macOS a default-priority thread
/// waits behind every other busy process: with 10 CPU-bound processes beside the node, 320 bots saw
/// about 2 900 outbox drops in 7 min while the shard (at the top priority) kept its ticks
/// (docs/performance.md). Linux nodes do not share their cores, so nothing is set there.
pub fn io_thread_start() {
    #[cfg(target_os = "macos")]
    if let Err(e) =
        thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max)
    {
        tracing::warn!(error = ?e, "io thread priority not set");
    }
}

#[cfg(unix)]
fn fifo(shard: u16) {
    use thread_priority::unix::{
        RealtimeThreadSchedulePolicy, ThreadSchedulePolicy, set_thread_priority_and_policy,
        thread_native_id,
    };
    let r = set_thread_priority_and_policy(
        thread_native_id(),
        thread_priority::ThreadPriority::Max,
        ThreadSchedulePolicy::Realtime(RealtimeThreadSchedulePolicy::Fifo),
    );
    if let Err(e) = r {
        tracing::warn!(shard, error = ?e, "SCHED_FIFO not set (needs CAP_SYS_NICE)");
    }
}

#[cfg(not(unix))]
fn fifo(shard: u16) {
    if let Err(e) =
        thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max)
    {
        tracing::warn!(shard, error = ?e, "thread priority not set");
    }
}
