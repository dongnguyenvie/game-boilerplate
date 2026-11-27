//! This tick's events, in a buffer of fixed capacity.

use rb_sim_contract::{EVENT_CAP, Event, EventKind};

#[derive(Debug)]
pub struct EventBuf {
    pub items: Vec<Event>,
    pub cap: u32,
    /// Events lost to a full buffer, since the world was made.
    pub dropped: u32,
}

/// By hand: a derived clone would shrink `items` to its length, and a later push would allocate.
impl Clone for EventBuf {
    fn clone(&self) -> Self {
        let mut copy = Self::new();
        copy.copy_from(self);
        copy
    }
}

impl EventBuf {
    pub(crate) fn new() -> Self {
        Self {
            items: Vec::with_capacity(EVENT_CAP as usize),
            cap: EVENT_CAP,
            dropped: 0,
        }
    }

    /// No allocation: `other` holds at most `cap` events.
    pub(crate) fn copy_from(&mut self, other: &Self) {
        let Self {
            items,
            cap,
            dropped,
        } = other;
        self.items.clear();
        self.items.extend_from_slice(items);
        self.cap = *cap;
        self.dropped = *dropped;
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
    }

    pub(crate) fn push(&mut self, kind: EventKind, tick: u32, at: (f32, f32), a: u32, b: u32) {
        if self.items.len() < self.cap as usize {
            self.items.push(Event {
                kind: kind as u32,
                tick,
                x: at.0,
                y: at.1,
                a,
                b,
            });
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }
}
