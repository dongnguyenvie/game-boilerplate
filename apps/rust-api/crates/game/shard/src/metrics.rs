use crossbeam_channel::{Receiver, Sender};
use hdrhistogram::Histogram;

/// The two queues of the metric swap: the shard sends a full set and takes back an empty one.
pub struct MetricsPipe {
    pub full_tx: Sender<Box<ShardMetrics>>,
    pub empty_rx: Receiver<Box<ShardMetrics>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub ticks: u64,
    pub ticks_dropped: u64,
    pub frames: u64,
    pub bytes_out: u64,
    pub outbox_drops: u64,
    pub input_late: u64,
    pub input_missing: u64,
    pub input_overflow: u64,
    pub panics: u64,
    pub kicks: u64,
    pub arena_grew: u64,
    /// Gauges, set at the swap.
    pub rooms: u32,
    pub players: u32,
}

pub struct ShardMetrics {
    pub shard: u16,
    pub step_us: Histogram<u32>,
    pub publish_us: Histogram<u32>,
    pub lateness_us: Histogram<u32>,
    pub busy_ratio_pct: Histogram<u32>,
    pub c: Counters,
}

fn hist(high: u64) -> Histogram<u32> {
    // 1 µs .. `high`, 3 significant figures; fixed size: `record` saturates instead of growing.
    // The bounds are constants, so this never fails.
    let mut h = match Histogram::new_with_bounds(1, high, 3) {
        Ok(h) => h,
        Err(e) => unreachable!("constant histogram bounds: {e:?}"),
    };
    h.auto(false);
    h
}

impl ShardMetrics {
    pub fn new(shard: u16) -> Self {
        Self {
            shard,
            step_us: hist(1_000_000),
            publish_us: hist(1_000_000),
            lateness_us: hist(1_000_000),
            busy_ratio_pct: hist(100),
            c: Counters::default(),
        }
    }

    /// Clears values (the consumer does this before sending the set back).
    pub fn reset(&mut self) {
        self.step_us.reset();
        self.publish_us.reset();
        self.lateness_us.reset();
        self.busy_ratio_pct.reset();
        self.c = Counters::default();
    }

    #[inline]
    pub(crate) fn rec(h: &mut Histogram<u32>, v: u64) {
        h.saturating_record(v.max(1));
    }
}
