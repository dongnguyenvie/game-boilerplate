use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub struct SessionConfig {
    pub hello_timeout: Duration,
    pub write_timeout: Duration,
    /// Closed after this long without any message.
    pub idle_timeout: Duration,
    /// (refill per second, burst).
    pub input_rate: (u32, u32),
    pub ctrl_rate: (u32, u32),
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            hello_timeout: Duration::from_secs(5),
            write_timeout: Duration::from_secs(2),
            idle_timeout: Duration::from_secs(10),
            input_rate: (120, 30),
            ctrl_rate: (10, 10),
        }
    }
}

/// A token bucket in µs time.
#[derive(Clone, Copy, Debug)]
pub struct TokenBucket {
    per_sec: u32,
    burst: u32,
    /// Tokens × 1e6 (fixed point).
    level: u64,
    last_us: u64,
}

impl TokenBucket {
    pub fn new((per_sec, burst): (u32, u32), now_us: u64) -> Self {
        Self {
            per_sec,
            burst,
            level: u64::from(burst) * 1_000_000,
            last_us: now_us,
        }
    }

    /// Takes one token; false when empty.
    pub fn take(&mut self, now_us: u64) -> bool {
        let dt = now_us.saturating_sub(self.last_us);
        self.last_us = now_us;
        let cap = u64::from(self.burst) * 1_000_000;
        self.level = (self.level + dt * u64::from(self.per_sec)).min(cap);
        if self.level >= 1_000_000 {
            self.level -= 1_000_000;
            true
        } else {
            false
        }
    }
}
