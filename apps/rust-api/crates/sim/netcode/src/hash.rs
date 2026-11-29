//! State-hash exchange: the room remembers its hashes, the client checks the ones it is sent.

const RING: usize = 64;

/// tick → `state_hash()` after that tick, the last 64 ticks.
pub struct HashRing {
    ticks: [u32; RING],
    hashes: [u64; RING],
    valid: [bool; RING],
}

impl Default for HashRing {
    fn default() -> Self {
        Self {
            ticks: [0; RING],
            hashes: [0; RING],
            valid: [false; RING],
        }
    }
}

impl HashRing {
    pub fn push(&mut self, tick: u32, hash: u64) {
        let i = tick as usize % RING;
        self.ticks[i] = tick;
        self.hashes[i] = hash;
        self.valid[i] = true;
    }

    pub fn get(&self, tick: u32) -> Option<u64> {
        let i = tick as usize % RING;
        (self.valid[i] && self.ticks[i] == tick).then_some(self.hashes[i])
    }

    pub fn clear(&mut self) {
        self.valid = [false; RING];
    }
}

const PENDING: usize = 8;

/// Server hashes the client has received but not checked yet (their tick is not confirmed).
#[derive(Default)]
pub struct HashCheck {
    pending: [(u32, u64); PENDING],
    len: usize,
}

impl HashCheck {
    /// Keeps the newest 8.
    pub fn push(&mut self, tick: u32, hash: u64) {
        if self.len == PENDING {
            self.pending.copy_within(1.., 0);
            self.len -= 1;
        }
        self.pending[self.len] = (tick, hash);
        self.len += 1;
    }

    /// Removes every entry with tick ≤ `confirmed` and returns the first whose hash `local`
    /// disagrees with: `(tick, client_hash, server_hash)`. A tick `local` no longer knows is skipped.
    pub fn check(
        &mut self,
        confirmed: u32,
        local: impl Fn(u32) -> Option<u64>,
    ) -> Option<(u32, u64, u64)> {
        let mut bad = None;
        let mut keep = 0;
        for i in 0..self.len {
            let (tick, hash) = self.pending[i];
            if tick > confirmed {
                self.pending[keep] = self.pending[i];
                keep += 1;
                continue;
            }
            if bad.is_none()
                && let Some(mine) = local(tick)
                && mine != hash
            {
                bad = Some((tick, mine, hash));
            }
        }
        self.len = keep;
        bad
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }
}
