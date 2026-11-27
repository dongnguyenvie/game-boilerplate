//! Per-player input jitter buffer and lead window (§5.3.1 step 1).

use rb_sim_netcode::InputFrame;

const RING: usize = 64;

/// Tick-tagged ring of the last 64 ticks of one player's input.
pub struct InputBuffer {
    ticks: [u32; RING],
    frames: [InputFrame; RING],
    valid: [bool; RING],
    /// Newest input tick received.
    pub newest: u32,
}

impl Default for InputBuffer {
    fn default() -> Self {
        Self {
            ticks: [0; RING],
            frames: [InputFrame::default(); RING],
            valid: [false; RING],
            newest: 0,
        }
    }
}

impl InputBuffer {
    /// Later duplicates are ignored.
    pub fn put(&mut self, tick: u32, f: InputFrame) {
        let i = tick as usize % RING;
        if self.valid[i] && self.ticks[i] == tick {
            return;
        }
        self.ticks[i] = tick;
        self.frames[i] = f;
        self.valid[i] = true;
        self.newest = self.newest.max(tick);
    }

    pub fn take(&mut self, tick: u32) -> Option<InputFrame> {
        let i = tick as usize % RING;
        if self.valid[i] && self.ticks[i] == tick {
            self.valid[i] = false;
            Some(self.frames[i])
        } else {
            None
        }
    }

    pub fn clear(&mut self) {
        self.valid = [false; RING];
        self.newest = 0;
    }
}

const LEAD: usize = 32;

/// The last 32 lead samples (deadline of the packet's newest tick − arrival), µs.
pub struct LeadWindow {
    samples: [i32; LEAD],
    len: usize,
    next: usize,
}

impl Default for LeadWindow {
    fn default() -> Self {
        Self {
            samples: [0; LEAD],
            len: 0,
            next: 0,
        }
    }
}

impl LeadWindow {
    pub fn push(&mut self, lead_us: i64) {
        self.samples[self.next] = lead_us.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        self.next = (self.next + 1) % LEAD;
        self.len = (self.len + 1).min(LEAD);
    }

    /// Minimum of the window (0 when empty).
    pub fn min(&self) -> i32 {
        self.samples[..self.len].iter().copied().min().unwrap_or(0)
    }

    /// The `Relay.lead_100us` value, saturating.
    pub fn lead_100us(&self) -> i16 {
        (self.min() / 100).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.next = 0;
    }
}
