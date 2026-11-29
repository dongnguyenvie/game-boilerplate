//! Prediction and rollback (§5.10.2).

use rb_sim_contract::Command;
use rb_sim_world::{World, WorldError};

use crate::input::InputFrame;
use crate::relay::{MAX_TICK_COMMANDS, TickInputs, to_commands};

const HIST: usize = 64;
/// The largest window the ring may hold: the input history also keeps the own inputs queued
/// ahead of the prediction (input delay), so it stays well under `HIST`.
const MAX_RING_WINDOW: u8 = 48;

pub struct Predictor {
    /// Predicted, at `predicted_tick`.
    world: World,
    /// State after tick t at `t % ring` (allocated at `new`).
    saved: Vec<World>,
    saved_tick: Vec<u32>,
    /// Per tick: what was used (confirmed if known, else predicted).
    inputs: [TickInputs; HIST],
    confirmed: [bool; HIST],
    /// Own input per tick.
    local: [InputFrame; HIST],
    /// The inputs of `confirmed_tick`: remote players repeat them (repeat-last).
    last_conf: TickInputs,
    confirmed_tick: u32,
    predicted_tick: u32,
    slot: u8,
    /// The prediction window in ticks (≤ ring − 2); the session adapts it to the RTT.
    window: u8,
    mismatch: Option<u32>,
    /// A tick needed for a rollback has left the ring: the caller must resync.
    lost: bool,
    cmds: [Command; MAX_TICK_COMMANDS],
}

impl Predictor {
    /// `world` is the loaded state; its tick is confirmed. Allocates the ring for a window of
    /// up to `max_predict` ticks, which is also the starting window.
    pub fn new(world: World, slot: u8, max_predict: u8) -> Self {
        let max_predict = max_predict.clamp(1, MAX_RING_WINDOW);
        let ring = usize::from(max_predict) + 2;
        let saved = vec![world.clone(); ring];
        let mut p = Predictor {
            world,
            saved,
            saved_tick: vec![u32::MAX; ring],
            inputs: [TickInputs::default(); HIST],
            confirmed: [false; HIST],
            local: [InputFrame::default(); HIST],
            last_conf: TickInputs::default(),
            confirmed_tick: 0,
            predicted_tick: 0,
            slot,
            window: max_predict,
            mismatch: None,
            lost: false,
            cmds: [Command::default(); MAX_TICK_COMMANDS],
        };
        p.anchor();
        p
    }

    /// Replaces the state with a full-state transfer (resync); no allocation.
    pub fn reset(&mut self, state: &[u8]) -> Result<(), WorldError> {
        self.world.load(state)?;
        self.anchor();
        Ok(())
    }

    /// Makes the current world the confirmed start.
    fn anchor(&mut self) {
        let tick = self.world.tick_count();
        self.confirmed = [false; HIST];
        self.saved_tick.fill(u32::MAX);
        self.last_conf = TickInputs::from_world(&self.world);
        let i = tick as usize % HIST;
        self.inputs[i] = self.last_conf;
        self.confirmed[i] = true;
        let r = self.ring_index(tick);
        self.saved[r].copy_from(&self.world);
        self.saved_tick[r] = tick;
        self.confirmed_tick = tick;
        self.predicted_tick = tick;
        self.mismatch = None;
        self.lost = false;
    }

    #[inline]
    fn ring_index(&self, tick: u32) -> usize {
        tick as usize % self.saved.len()
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn slot(&self) -> u8 {
        self.slot
    }

    pub fn confirmed_tick(&self) -> u32 {
        self.confirmed_tick
    }

    pub fn predicted_tick(&self) -> u32 {
        self.predicted_tick
    }

    /// The current prediction window in ticks.
    pub fn window(&self) -> u8 {
        self.window
    }

    /// The largest window the ring holds (`max_predict` of `new`).
    pub fn max_window(&self) -> u8 {
        (self.saved.len() - 2) as u8
    }

    /// Sets the prediction window, clamped to `1..=max_window()`. A window under the current
    /// depth only stalls until the confirmed tick catches up.
    pub fn set_window(&mut self, ticks: u8) {
        self.window = ticks.clamp(1, self.max_window());
    }

    /// True when one more tick can be predicted (depth under the window).
    pub fn can_step(&self) -> bool {
        self.depth() < u32::from(self.window)
    }

    /// Queues the own input of a tick ahead of the prediction (input delay). `step_queued`
    /// predicts with it.
    pub fn set_local(&mut self, tick: u32, own: InputFrame) {
        self.local[tick as usize % HIST] = own;
    }

    /// Ticks predicted past the confirmed one.
    pub fn depth(&self) -> u32 {
        self.predicted_tick.saturating_sub(self.confirmed_tick)
    }

    /// True once a needed tick left the ring; cleared by `reset`.
    pub fn lost(&self) -> bool {
        self.lost
    }

    /// Own input used for `tick`, if still in the history.
    pub fn local_input(&self, tick: u32) -> InputFrame {
        self.local[tick as usize % HIST]
    }

    /// The confirmed inputs of `tick`, if still in the history (the `prev` of a relay block).
    pub fn confirmed_inputs(&self, tick: u32) -> Option<&TickInputs> {
        let i = tick as usize % HIST;
        (self.confirmed[i] && self.inputs[i].tick == tick).then_some(&self.inputs[i])
    }

    /// The inputs of `confirmed_tick`.
    pub fn last_confirmed(&self) -> &TickInputs {
        &self.last_conf
    }

    /// The prediction for `tick`: remote = last confirmed, own = the local input.
    fn predicted_inputs(&self, tick: u32) -> TickInputs {
        let mut t = TickInputs {
            tick,
            active: self.last_conf.active,
            inputs: self.last_conf.inputs,
            ..TickInputs::default()
        };
        let s = usize::from(self.slot);
        if t.has(s) {
            t.inputs[s] = self.local[tick as usize % HIST];
        }
        t
    }

    /// Applies `inputs[tick]`, ticks and saves.
    fn simulate(&mut self, tick: u32) {
        let ti = self.inputs[tick as usize % HIST];
        let n = to_commands(&ti, &mut self.cmds);
        self.world.apply(&self.cmds[..n]);
        self.world.tick();
        let r = self.ring_index(tick);
        self.saved[r].copy_from(&self.world);
        self.saved_tick[r] = tick;
        self.predicted_tick = tick;
    }

    /// Predicts `predicted_tick + 1` with `own`. False (no step) when the prediction is
    /// `window` ticks ahead of the confirmed tick (stall).
    pub fn step(&mut self, own: InputFrame) -> bool {
        if !self.can_step() {
            return false;
        }
        self.set_local(self.predicted_tick.wrapping_add(1), own);
        self.step_queued()
    }

    /// Predicts `predicted_tick + 1` with the own input queued by `set_local`. False (no step)
    /// at the window (stall).
    pub fn step_queued(&mut self) -> bool {
        if !self.can_step() {
            return false;
        }
        let t = self.predicted_tick.wrapping_add(1);
        let i = t as usize % HIST;
        if !(self.confirmed[i] && self.inputs[i].tick == t) {
            self.confirmed[i] = false;
            self.inputs[i] = self.predicted_inputs(t);
        }
        self.simulate(t);
        true
    }

    /// One authoritative tick (in order). Records it and notes the first mismatch.
    pub fn confirm(&mut self, t: &TickInputs) {
        let i = t.tick as usize % HIST;
        if t.tick <= self.predicted_tick {
            if self.predicted_tick - t.tick >= self.saved.len() as u32 {
                self.lost = true;
            } else if self.mismatch.is_none() && self.inputs[i] != *t {
                self.mismatch = Some(t.tick);
            }
        }
        self.inputs[i] = *t;
        self.confirmed[i] = true;
        self.confirmed_tick = t.tick;
        self.last_conf = *t;
    }

    /// Rolls back to the first mismatch and re-simulates up to the predicted tick, then runs
    /// confirmed ticks past it (the client was behind). Returns the ticks simulated.
    pub fn reconcile(&mut self) -> u32 {
        let mut n = 0;
        if let Some(m) = self.mismatch.take() {
            let base = m.wrapping_sub(1);
            let r = self.ring_index(base);
            if self.saved_tick[r] != base {
                self.lost = true;
                return 0;
            }
            self.world.copy_from(&self.saved[r]);
            let end = self.predicted_tick;
            for t in m..=end {
                let i = t as usize % HIST;
                if !(self.confirmed[i] && self.inputs[i].tick == t) {
                    self.inputs[i] = self.predicted_inputs(t);
                }
                self.simulate(t);
                n += 1;
            }
        }
        while self.predicted_tick < self.confirmed_tick {
            let t = self.predicted_tick + 1;
            let i = t as usize % HIST;
            self.local[i] = self.inputs[i].input(usize::from(self.slot));
            self.simulate(t);
            n += 1;
        }
        n
    }

    /// `World::debug_nudge` on the current world and every saved one, so a rollback keeps it.
    pub fn debug_nudge(&mut self) {
        self.world.debug_nudge();
        for (w, &t) in self.saved.iter_mut().zip(&self.saved_tick) {
            if t != u32::MAX {
                w.debug_nudge();
            }
        }
    }

    /// The state after `tick`, if it is still in the ring.
    pub fn world_at(&self, tick: u32) -> Option<&World> {
        let r = self.ring_index(tick);
        (self.saved_tick[r] == tick).then(|| &self.saved[r])
    }

    /// `state_hash()` after `tick`, if it is still in the ring.
    pub fn hash_at(&self, tick: u32) -> Option<u64> {
        let r = self.ring_index(tick);
        (self.saved_tick[r] == tick).then(|| self.saved[r].state_hash())
    }
}
