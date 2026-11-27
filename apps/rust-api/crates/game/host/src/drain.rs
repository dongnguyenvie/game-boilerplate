use std::sync::atomic::{AtomicBool, Ordering};

/// Set on SIGTERM: no new matches here, the heartbeat says so, `/readyz` turns 503.
#[derive(Default)]
pub struct Draining(AtomicBool);

impl Draining {
    pub fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
