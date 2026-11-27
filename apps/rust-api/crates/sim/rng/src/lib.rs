//! Seeded PRNG whose state serializes, so a checkpoint resumes the same stream (spec §8).

const MULTIPLIER: u64 = 6_364_136_223_846_793_005;
const F32_SCALE: f32 = 1.0 / 16_777_216.0;

/// Stream ids used by the world. Each rule draws from its own stream, so changing the bots does
/// not move the decorations.
pub mod stream {
    pub const WORLD_INIT: u64 = 1;
    pub const RESPAWN: u64 = 2;
    pub const BOTS: u64 = 3;
}

/// PCG-XSH-RR 32: 64-bit state, 64-bit odd increment. Plain data, so checkpoints copy it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcg32 {
    state: u64,
    inc: u64,
}

impl Pcg32 {
    /// Standard PCG seeding.
    pub const fn new(seed: u64, stream: u64) -> Self {
        let inc = (stream << 1) | 1;
        // state 0 stepped once is `inc`; then add the seed and step again.
        let state = inc
            .wrapping_add(seed)
            .wrapping_mul(MULTIPLIER)
            .wrapping_add(inc);
        Self { state, inc }
    }

    pub fn next_u32(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(MULTIPLIER).wrapping_add(self.inc);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        xorshifted.rotate_right((old >> 59) as u32)
    }

    /// Uniform in [0, 1). The top 24 bits convert to f32 exactly.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * F32_SCALE
    }

    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }

    /// Uniform in [0, n) for `n > 0` (multiply-shift; `n == 0` gives 0).
    pub fn below(&mut self, n: u32) -> u32 {
        ((u64::from(self.next_u32()) * u64::from(n)) >> 32) as u32
    }

    /// `[state lo, state hi, increment lo, increment hi]`, for hashes and checkpoints.
    pub const fn state(&self) -> [u32; 4] {
        [
            self.state as u32,
            (self.state >> 32) as u32,
            self.inc as u32,
            (self.inc >> 32) as u32,
        ]
    }

    /// Restores a [`Pcg32::state`]. The increment is forced odd.
    pub const fn from_state(s: [u32; 4]) -> Self {
        Self {
            state: s[0] as u64 | ((s[1] as u64) << 32),
            inc: (s[2] as u64 | ((s[3] as u64) << 32)) | 1,
        }
    }
}
