use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};

/// Microseconds since a process-wide epoch (shared by every shard and the sessions).
#[derive(Clone, Copy, Debug)]
pub struct TickClock {
    epoch: Instant,
}

impl TickClock {
    pub fn new(epoch: Instant) -> Self {
        Self { epoch }
    }

    #[inline]
    pub fn now_us(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }

    pub fn epoch(&self) -> Instant {
        self.epoch
    }
}

/// Waits until `deadline_us` or the next message on `rx`, whichever comes first. Sleeps on the
/// channel until `spin_us` before the deadline, then spins. Returns the message, if one came.
pub fn sleep_until<T>(
    clock: &TickClock,
    deadline_us: u64,
    spin_us: u32,
    rx: &Receiver<T>,
) -> Option<T> {
    let now = clock.now_us();
    let spin = u64::from(spin_us);
    if deadline_us > now + spin {
        match rx.recv_timeout(Duration::from_micros(deadline_us - now - spin)) {
            Ok(m) => return Some(m),
            Err(RecvTimeoutError::Timeout) => {}
            // No sender left: nothing will wake the loop; fall through to the deadline.
            Err(RecvTimeoutError::Disconnected) => {}
        }
    }
    while clock.now_us() < deadline_us {
        if let Ok(m) = rx.try_recv() {
            return Some(m);
        }
        std::hint::spin_loop();
    }
    None
}
