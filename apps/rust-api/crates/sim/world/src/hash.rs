//! The state hash: word-wise FNV-1a 64. The algorithm and the field order are fixed: changing
//! either changes every recorded hash.

use rb_sim_math::canonical_bits;

const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x100_0000_01b3;

/// One xor and multiply per u32 word. There is no `usize` method: lengths are hashed as u32.
#[derive(Clone, Copy, Debug)]
pub struct StateHasher(u64);

impl Default for StateHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl StateHasher {
    pub const fn new() -> Self {
        Self(OFFSET)
    }

    #[inline]
    pub fn u32(&mut self, v: u32) {
        self.0 = (self.0 ^ u64::from(v)).wrapping_mul(PRIME);
    }

    /// Hashes the canonical bits, so every NaN is the same.
    #[inline]
    pub fn f32(&mut self, v: f32) {
        self.u32(canonical_bits(v));
    }

    /// The low word, then the high word.
    #[inline]
    pub fn u64(&mut self, v: u64) {
        self.u32(v as u32);
        self.u32((v >> 32) as u32);
    }

    pub const fn finish(&self) -> u64 {
        self.0
    }
}

impl WordSink for StateHasher {
    #[inline]
    fn word(&mut self, v: u32) {
        self.u32(v);
    }
}

/// Where the state walk (`World::walk`) puts its words: the hash, the saved bytes or a count. One
/// walk feeds all three, so they cannot cover different fields.
pub(crate) trait WordSink {
    fn word(&mut self, v: u32);

    /// Names the words that follow (`state_diff`); the hash and the bytes ignore it.
    #[inline]
    fn field(&mut self, _name: &'static str) {}

    /// The canonical bits, so every NaN is the same.
    #[inline]
    fn float(&mut self, v: f32) {
        self.word(canonical_bits(v));
    }

    fn words(&mut self, v: &[u32]) {
        for &w in v {
            self.word(w);
        }
    }

    fn floats(&mut self, v: &[f32]) {
        for &f in v {
            self.float(f);
        }
    }

    fn halves(&mut self, v: &[u16]) {
        for &w in v {
            self.word(u32::from(w));
        }
    }

    fn bytes(&mut self, v: &[u8]) {
        for &b in v {
            self.word(u32::from(b));
        }
    }
}
