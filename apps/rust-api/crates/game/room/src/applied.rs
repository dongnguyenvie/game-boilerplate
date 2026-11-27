//! What the room applied, the last 64 ticks: the relay source and the in-memory tick log.

use rb_sim_netcode::{EncodedBlock, TickInputs, encode_tick_block};

pub const APPLIED: usize = 64;

pub struct AppliedRing {
    inputs: Box<[TickInputs; APPLIED]>,
    blocks: Box<[EncodedBlock; APPLIED]>,
    last: TickInputs,
    newest: u32,
}

impl AppliedRing {
    /// `start` is the inputs of the world's current tick (the `prev` of the first block).
    pub fn new(start: TickInputs) -> Self {
        Self {
            inputs: Box::new([TickInputs::default(); APPLIED]),
            blocks: Box::new([EncodedBlock::default(); APPLIED]),
            last: start,
            newest: start.tick,
        }
    }

    pub fn prev(&self) -> &TickInputs {
        &self.last
    }

    pub fn newest(&self) -> u32 {
        self.newest
    }

    /// Records tick `t.tick` and encodes its block against the previous tick (once per tick).
    pub fn push(&mut self, t: &TickInputs) {
        let i = t.tick as usize % APPLIED;
        encode_tick_block(t, &self.last, &mut self.blocks[i]);
        self.inputs[i] = *t;
        self.last = *t;
        self.newest = t.tick;
    }

    /// The block of `tick`, if still in the ring.
    pub fn block(&self, tick: u32) -> Option<&EncodedBlock> {
        let i = tick as usize % APPLIED;
        (self.inputs[i].tick == tick && tick <= self.newest && self.newest - tick < APPLIED as u32)
            .then_some(&self.blocks[i])
    }

    pub fn inputs(&self, tick: u32) -> Option<&TickInputs> {
        let i = tick as usize % APPLIED;
        (self.inputs[i].tick == tick && tick <= self.newest && self.newest - tick < APPLIED as u32)
            .then_some(&self.inputs[i])
    }
}
