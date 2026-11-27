//! Client clock sync and input-lead control (§5.10.3).

use crate::msg::Pong;

const WINDOW: usize = 16;

#[derive(Clone, Copy, Default)]
struct Sample {
    rtt_us: u32,
    /// Estimated server tick × 256 at `at_us`.
    tick_q8: u32,
    at_us: u64,
}

/// Ping/Pong samples: the estimate comes from the minimum-RTT sample of the last 16.
pub struct ClockSync {
    hz: u32,
    samples: [Sample; WINDOW],
    len: usize,
    next: usize,
}

impl ClockSync {
    pub fn new(tick_hz: u16) -> Self {
        Self {
            hz: u32::from(tick_hz.max(1)),
            samples: [Sample::default(); WINDOW],
            len: 0,
            next: 0,
        }
    }

    /// Samples of a clock at `tick_hz` (a resume keeps them).
    pub fn has_rate(&self, tick_hz: u16) -> bool {
        self.len > 0 && self.hz == u32::from(tick_hz.max(1))
    }

    #[inline]
    fn us_to_q8(&self, us: u64) -> u64 {
        us * u64::from(self.hz) * 256 / 1_000_000
    }

    pub fn on_pong(&mut self, pong: &Pong, now_us: u64) {
        let rtt_us = (now_us as u32).wrapping_sub(pong.client_us);
        if rtt_us > 10_000_000 {
            return; // a Pong for a Ping of an earlier connection, or a clock jump
        }
        let ahead = self.us_to_q8(u64::from(rtt_us / 2));
        self.samples[self.next] = Sample {
            rtt_us,
            tick_q8: pong.server_tick_q8.saturating_add(ahead as u32),
            at_us: now_us,
        };
        self.next = (self.next + 1) % WINDOW;
        self.len = (self.len + 1).min(WINDOW);
    }

    pub fn has_samples(&self) -> bool {
        self.len > 0
    }

    fn best(&self) -> Option<&Sample> {
        self.samples[..self.len].iter().min_by_key(|s| s.rtt_us)
    }

    /// Minimum RTT of the window (0 before the first Pong).
    pub fn rtt_us(&self) -> u32 {
        self.best().map_or(0, |s| s.rtt_us)
    }

    /// Median absolute deviation of RTT in the window (from the median). A median, not a
    /// mean: on TCP a lost segment holds the stream about one more RTT, and with 1 % loss a few
    /// of 16 samples carry that; a mean deviation grew 4× on them and the lead target and the
    /// input delay followed (docs/decisions.md). About the mean deviation on normal jitter.
    pub fn jitter_us(&self) -> u32 {
        if self.len == 0 {
            return 0;
        }
        let mut v = [0u32; WINDOW];
        let v = &mut v[..self.len];
        for (d, s) in v.iter_mut().zip(&self.samples) {
            *d = s.rtt_us;
        }
        let mid = median(v);
        for d in v.iter_mut() {
            *d = d.abs_diff(mid);
        }
        median(v)
    }

    /// The estimated server tick × 256 at `now_us`.
    pub fn server_tick_q8(&self, now_us: u64) -> Option<u32> {
        let s = self.best()?;
        let q8 = u64::from(s.tick_q8) + self.us_to_q8(now_us.saturating_sub(s.at_us));
        Some(q8.min(u64::from(u32::MAX)) as u32)
    }

    pub fn reset(&mut self) {
        self.len = 0;
        self.next = 0;
    }
}

/// The median of `v` (sorts it; the mean of the middle two for an even length).
fn median(v: &mut [u32]) -> u32 {
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        ((u64::from(v[n / 2 - 1]) + u64::from(v[n / 2])) / 2) as u32
    }
}

const ALPHA: f32 = 0.1;
const MAX_ADJUST: f32 = 0.03;
/// `rate = 1 − error / ((GAIN_TICKS + 2 × rtt / dt) × dt)`. The lead feedback is a minimum over
/// 32 packets and comes back after one RTT, so a rising lead shows up 32 ticks + RTT late: at
/// 8 × dt the clock kept speeding up through that delay and the lead swung between −0.6 and
/// +8 ms (T8, docs/decisions.md).
const GAIN_TICKS: i32 = 32;
/// Feedbacks past the snap threshold before a snap once settled, plus one RTT of them: the
/// room's lead is a minimum over 32 inputs, so a late burst stays in it for 32 inputs and its
/// own length, and on a 1 % lossy path at 300 ms those bursts chain (64 still snapped ~6 times a
/// minute). A settled clock only drifts, which the rate follows; what moves it at once (start,
/// resume, ticks dropped in a background tab) unsettles it (`unsettle`).
const SNAP_AFTER: i32 = 160;
/// Feedbacks within the threshold before a large error waits for `SNAP_AFTER` (about 2 s: the
/// first ones reflect inputs sent before the clock had its RTT samples).
const SETTLED: u32 = 120;

/// Turns the server's lead feedback into a local tick-rate multiplier.
pub struct LeadController {
    rate: f32,
    error_us: i32,
    target_us: i32,
    snap: i32,
    /// Feedback ignored after a snap until it reflects the snap.
    cooldown: u32,
    /// Feedbacks in a row past the snap threshold, on the same side (sign).
    over: i32,
    /// Feedbacks within the snap threshold since the reset. From `SETTLED` on, a large error
    /// is a spike until it lasts; before, it is the start estimate's and snaps at once.
    settled: u32,
}

impl Default for LeadController {
    fn default() -> Self {
        Self {
            rate: 1.0,
            error_us: 0,
            target_us: 2000,
            snap: 0,
            cooldown: 0,
            over: 0,
            settled: 0,
        }
    }
}

impl LeadController {
    /// Target = `max(2 ms, 2 × jitter)`; `error = lead − target`. Too early (positive error) →
    /// run slower; late → faster. `|error| > 4 × dt` snaps: at once while the clock settles
    /// (the start estimate), then once it has lasted longer than a spike can (`SNAP_AFTER` + one RTT of feedbacks): on TCP a lost segment holds the inputs
    /// about one RTT, the room's minimum keeps that for 32 inputs, and snapping on it ran the
    /// clock a full RTT early, then held it back (freezes, docs/decisions.md). Until then the
    /// rate holds.
    pub fn on_feedback(&mut self, lead_100us: i16, rtt_us: u32, jitter_us: u32, dt_us: u32) {
        let dt = dt_us.max(1) as i32;
        self.target_us = (2 * jitter_us).max(2000).min(i32::MAX as u32) as i32;
        let lead_us = i32::from(lead_100us) * 100;
        let error = lead_us - self.target_us;
        self.error_us = error;
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return;
        }
        if error.abs() > 4 * dt {
            let side = error.signum();
            self.over = if self.over.signum() == side {
                self.over + side
            } else {
                side
            };
            let lasts = SNAP_AFTER + (rtt_us / dt_us.max(1)).min(1_000) as i32;
            if self.settled >= SETTLED && self.over.abs() <= lasts {
                return;
            }
            self.over = 0;
            // Positive error: inputs arrive too early, hold ticks. Negative: run extra ticks.
            self.snap = -(error / dt);
            self.rate = 1.0;
            // The lead is a minimum over 32 packets and comes back after one RTT.
            self.cooldown = 40 + 2 * rtt_us / dt_us.max(1);
            return;
        }
        self.over = 0;
        self.settled = self.settled.saturating_add(1);
        let delay_ticks = (2 * rtt_us / dt_us.max(1)).min(1_000) as i32;
        let gain = (GAIN_TICKS + delay_ticks) as f32 * dt as f32;
        let adjust = (error as f32 / gain).clamp(-MAX_ADJUST, MAX_ADJUST);
        let raw = 1.0 - adjust;
        self.rate += (raw - self.rate) * ALPHA;
    }

    /// Local tick rate multiplier, 0.97..=1.03.
    pub fn rate(&self) -> f32 {
        self.rate.clamp(1.0 - MAX_ADJUST, 1.0 + MAX_ADJUST)
    }

    /// Non-zero once after a large error: + run that many ticks now, − hold that many.
    pub fn snap_ticks(&mut self) -> i32 {
        core::mem::take(&mut self.snap)
    }

    /// A snap is waiting for `snap_ticks`.
    pub fn snap_pending(&self) -> bool {
        self.snap != 0
    }

    pub fn error_us(&self) -> i32 {
        self.error_us
    }

    pub fn target_us(&self) -> i32 {
        self.target_us
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The local clock jumped (ticks dropped): the next large error snaps at once.
    pub fn unsettle(&mut self) {
        self.settled = 0;
        self.over = 0;
    }
}
