//! Shard threads: N rooms, deadline scheduler, queues, catch_unwind, tick histograms
//! (`docs/specs/server.md` §5.4). No tokio; only `try_send`/`try_recv`/`recv_timeout`.

mod clock;
mod ctl;
mod effect;
mod metrics;
mod run;

use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::thread::JoinHandle;

use crossbeam_channel::Sender;

pub use clock::{TickClock, sleep_until};
pub use ctl::ShardCtl;
pub use effect::Effect;
pub use metrics::{Counters, MetricsPipe, ShardMetrics};

/// Default `spin_us`: how long the shard spins before each tick deadline instead of sleeping.
/// macOS coalesces timers, so a 250 µs spin left tick lateness p99 near 1 ms (budget 100 µs) even at
/// the top QoS class; 6 ms covers the coalescing window (docs/performance.md, docs/decisions.md).
/// Linux wakes within the 250 µs window.
pub const DEFAULT_SPIN_US: u32 = if cfg!(target_os = "macos") { 6000 } else { 250 };

pub struct ShardConfig {
    pub index: u16,
    pub max_rooms: u16,
    pub spin_us: u32,
    pub max_catch_up: u8,
    pub ctl_batch: u16,
    pub metrics_period_ms: u32,
    /// Pin / timerslack / FIFO priority, from `bins/game`.
    pub on_thread_start: Option<Box<dyn FnOnce(u16) + Send>>,
}

impl ShardConfig {
    pub fn new(index: u16) -> Self {
        Self {
            index,
            max_rooms: 40,
            spin_us: DEFAULT_SPIN_US,
            max_catch_up: 3,
            ctl_batch: 64,
            metrics_period_ms: 1000,
            on_thread_start: None,
        }
    }
}

pub struct ShardHandle {
    pub index: u16,
    pub ctl: Sender<ShardCtl>,
    /// Rooms on this shard (placement reads it).
    pub rooms: Arc<AtomicU32>,
    pub thread: JoinHandle<()>,
}

/// Control queue depth per shard.
pub const CTL_QUEUE: usize = 1024;

/// A built shard loop, not yet running. `spawn_shard` runs it on its own thread; a test can run
/// it on a thread it owns (to count that thread's allocations, T4).
pub struct ShardLoop(run::Shard);

impl ShardLoop {
    /// Runs until `Shutdown`, or `Drain` and no room left.
    pub fn run(self) {
        self.0.run();
    }
}

/// Builds one shard: everything the loop needs is allocated here (D1). Returns the loop, its
/// control sender and its room gauge.
pub fn build_shard(
    cfg: ShardConfig,
    clock: TickClock,
    effects: Sender<crate::Effect>,
    metrics: MetricsPipe,
) -> (ShardLoop, Sender<ShardCtl>, Arc<AtomicU32>) {
    let (ctl_tx, ctl_rx) = crossbeam_channel::bounded(CTL_QUEUE);
    let rooms = Arc::new(AtomicU32::new(0));
    let state = run::Shard::new(cfg, clock, ctl_rx, effects, metrics, rooms.clone());
    (ShardLoop(state), ctl_tx, rooms)
}

/// Starts one shard thread. Everything it needs is allocated here, before the loop (D1).
pub fn spawn_shard(
    cfg: ShardConfig,
    clock: TickClock,
    effects: Sender<crate::Effect>,
    metrics: MetricsPipe,
) -> std::io::Result<ShardHandle> {
    let index = cfg.index;
    let (shard, ctl, rooms) = build_shard(cfg, clock, effects, metrics);
    let thread = std::thread::Builder::new()
        .name(format!("shard-{index}"))
        .spawn(move || shard.run())?;
    Ok(ShardHandle {
        index,
        ctl,
        rooms,
        thread,
    })
}
