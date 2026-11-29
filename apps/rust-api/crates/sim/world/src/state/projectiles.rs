//! Projectile slots with a LIFO free stack. A slot index is stable for a projectile's life.

use crate::hash::WordSink;
use crate::state::PLAYERS;

#[derive(Debug)]
pub struct Projectiles {
    pub cap: u32,
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    pub vx: Vec<f32>,
    pub vy: Vec<f32>,
    /// Ticks left; 0 is a free slot.
    pub life: Vec<u32>,
    pub owner: Vec<u8>,
    pub generation: Vec<u16>,
    /// 1 on the spawn tick.
    pub teleport: Vec<u8>,
    /// Free slots; never grows past `cap`.
    pub free: Vec<u32>,
    pub live: u32,
    /// The slots whose `teleport` is set: one shot per player per tick at most.
    pub(crate) spawned: [u32; PLAYERS],
    pub(crate) spawned_len: u32,
}

/// By hand: a derived clone would shrink `free` to its length, and a later push would allocate.
impl Clone for Projectiles {
    fn clone(&self) -> Self {
        let mut copy = Self::new(self.cap);
        copy.copy_from(self);
        copy
    }
}

impl Projectiles {
    pub(crate) fn new(cap: u32) -> Self {
        let n = cap as usize;
        let mut free = Vec::with_capacity(n);
        // Reversed, so slot 0 is used first.
        free.extend((0..cap).rev());
        Self {
            cap,
            x: vec![0.0; n],
            y: vec![0.0; n],
            vx: vec![0.0; n],
            vy: vec![0.0; n],
            life: vec![0; n],
            owner: vec![0; n],
            generation: vec![0; n],
            teleport: vec![0; n],
            free,
            live: 0,
            spawned: [0; PLAYERS],
            spawned_len: 0,
        }
    }

    /// Copies `other`, which has the same capacity. No allocation. Every field is named, so a new
    /// one cannot be forgotten.
    pub(crate) fn copy_from(&mut self, other: &Self) {
        let Self {
            cap,
            x,
            y,
            vx,
            vy,
            life,
            owner,
            generation,
            teleport,
            free,
            live,
            spawned,
            spawned_len,
        } = other;
        self.cap = *cap;
        self.x.copy_from_slice(x);
        self.y.copy_from_slice(y);
        self.vx.copy_from_slice(vx);
        self.vy.copy_from_slice(vy);
        self.life.copy_from_slice(life);
        self.owner.copy_from_slice(owner);
        self.generation.copy_from_slice(generation);
        self.teleport.copy_from_slice(teleport);
        self.free.clear();
        self.free.extend_from_slice(free);
        self.live = *live;
        self.spawned = *spawned;
        self.spawned_len = *spawned_len;
    }

    /// Takes a free slot and marks it as spawned in this tick; `None` when all are live.
    pub(crate) fn alloc(&mut self) -> Option<usize> {
        let slot = self.free.pop()?;
        let i = slot as usize;
        self.generation[i] = self.generation[i].wrapping_add(1);
        self.teleport[i] = 1;
        self.spawned[self.spawned_len as usize] = slot;
        self.spawned_len += 1;
        self.live = self.live.wrapping_add(1);
        Some(i)
    }

    /// Frees the live slot `i`. The push stays within the capacity of `free`.
    pub(crate) fn release(&mut self, i: usize) {
        self.life[i] = 0;
        self.free.push(i as u32);
        self.live = self.live.saturating_sub(1);
    }

    /// Clears the teleport marks of the last tick.
    pub(crate) fn clear_teleport(&mut self) {
        for k in 0..self.spawned_len as usize {
            self.teleport[self.spawned[k] as usize] = 0;
        }
        self.spawned_len = 0;
    }

    /// Every slot, free or not, then the free stack. `spawned` repeats `teleport`.
    pub(crate) fn walk(&self, h: &mut impl WordSink) {
        h.field("projectiles.x");
        h.floats(&self.x);
        h.field("projectiles.y");
        h.floats(&self.y);
        h.field("projectiles.vx");
        h.floats(&self.vx);
        h.field("projectiles.vy");
        h.floats(&self.vy);
        h.field("projectiles.life");
        h.words(&self.life);
        h.field("projectiles.owner");
        h.bytes(&self.owner);
        h.field("projectiles.generation");
        h.halves(&self.generation);
        h.field("projectiles.teleport");
        h.bytes(&self.teleport);
        h.field("projectiles.free_len");
        h.word(self.free.len() as u32);
        h.field("projectiles.free");
        h.words(&self.free);
        h.field("projectiles.live");
        h.word(self.live);
    }
}
