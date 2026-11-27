//! The room's tick timeline (D13): shared by the shard (deadlines) and the sessions (Pong, lead
//! feedback) through an `Arc`. Relaxed atomics; a reader may see a stale epoch for one tick.

use core::sync::atomic::{AtomicU64, Ordering};

pub struct TickTimeline {
    epoch_us: AtomicU64,
    hz: u16,
}

impl TickTimeline {
    pub fn new(epoch_us: u64, hz: u16) -> Self {
        Self {
            epoch_us: AtomicU64::new(epoch_us),
            hz: hz.max(1),
        }
    }

    pub fn hz(&self) -> u16 {
        self.hz
    }

    pub fn epoch_us(&self) -> u64 {
        self.epoch_us.load(Ordering::Relaxed)
    }

    /// When tick `tick` is due: `epoch + tick·1e6/hz`.
    #[inline]
    pub fn deadline_us(&self, tick: u32) -> u64 {
        self.epoch_us() + u64::from(tick) * 1_000_000 / u64::from(self.hz)
    }

    /// The fractional tick at `now_us`, × 256 (0 before the epoch, saturating at `u32::MAX`).
    #[inline]
    pub fn tick_q8_at(&self, now_us: u64) -> u32 {
        let since = now_us.saturating_sub(self.epoch_us());
        let q8 = u128::from(since) * u128::from(self.hz) * 256 / 1_000_000;
        q8.min(u128::from(u32::MAX)) as u32
    }

    /// Moves the epoch `ticks` later (D5: the shard was late and skips ahead without catch-up).
    pub fn shift(&self, ticks: u32) {
        let by = u64::from(ticks) * 1_000_000 / u64::from(self.hz);
        self.epoch_us.fetch_add(by, Ordering::Relaxed);
    }
}
