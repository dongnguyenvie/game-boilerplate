//! Full-state transfer (§4.5): `World::save_into` bytes split into `StateChunk`s.

use crate::error::DecodeError;
use crate::msg::StateChunk;

pub const STATE_CHUNK_MAX: usize = 8 * 1024;
/// Largest state a client accepts (a 4 096-projectile world is well under it).
pub const STATE_LEN_MAX: u32 = 1 << 20;

/// `(offset, bytes)` of each chunk, in order.
pub fn chunk_state(state: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    state
        .chunks(STATE_CHUNK_MAX)
        .enumerate()
        .map(|(i, c)| ((i * STATE_CHUNK_MAX) as u32, c))
}

#[derive(Default)]
pub struct StateAssembler {
    buf: Vec<u8>,
    tick: u32,
    total: u32,
    active: bool,
}

impl StateAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a sequence. Reuses the buffer capacity (allocates only when a state is larger than
    /// any before).
    pub fn begin(&mut self, state_tick: u32, total_len: u32) {
        self.buf.clear();
        self.buf.reserve(total_len as usize);
        self.tick = state_tick;
        self.total = total_len;
        self.active = true;
    }

    /// The tick of the sequence in progress.
    pub fn state_tick(&self) -> u32 {
        self.tick
    }

    /// Adds a chunk. A chunk at offset 0 starts a new sequence (a resync's state replaces one in
    /// progress). `Some(state)` when the sequence is complete.
    pub fn push(&mut self, c: &StateChunk<'_>) -> Result<Option<&[u8]>, DecodeError> {
        if c.total_len == 0 || c.total_len > STATE_LEN_MAX {
            return Err(DecodeError::BadLength);
        }
        if c.offset == 0 {
            self.begin(c.state_tick, c.total_len);
        }
        let got = self.buf.len() as u64;
        if !self.active
            || c.state_tick != self.tick
            || c.total_len != self.total
            || u64::from(c.offset) != got
            || got + c.bytes.len() as u64 > u64::from(self.total)
        {
            return Err(DecodeError::BadValue);
        }
        self.buf.extend_from_slice(c.bytes);
        if self.buf.len() as u64 == u64::from(self.total) {
            self.active = false;
            Ok(Some(&self.buf))
        } else {
            Ok(None)
        }
    }
}
