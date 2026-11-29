//! Agent debug: the room's side of a client desync (`docs/debug.md`). Off unless
//! `RoomConfig::keep_states` > 0, which only an `agent-debug` game server sets. The buffers are
//! allocated in `Room::new`; one dump per room leaves the room (the shard takes it).

use rb_sim_netcode::MatchId;
use rb_sim_world::World;

/// The room's state at the tick a client reported a desync for.
#[derive(Debug)]
pub struct DesyncState {
    pub match_id: MatchId,
    pub mode: u16,
    pub seed: u64,
    pub slot: u8,
    pub tick: u32,
    /// The hash the client computed for `tick`.
    pub client_hash: u64,
    pub server_hash: u64,
    /// `World::save_into` bytes after `tick`.
    pub state: Vec<u8>,
}

pub(crate) struct KeptStates {
    /// The tick each buffer holds (`u32::MAX`: none).
    ticks: Vec<u32>,
    states: Vec<Vec<u8>>,
    spare: Option<Box<DesyncState>>,
    out: Option<Box<DesyncState>>,
}

impl KeptStates {
    /// `n` buffers of `size` bytes, plus one for the dump; nothing when `n` is 0.
    pub(crate) fn new(n: u8, size: usize, match_id: MatchId, mode: u16, seed: u64) -> Self {
        let n = usize::from(n);
        let spare = (n > 0).then(|| {
            Box::new(DesyncState {
                match_id,
                mode,
                seed,
                slot: 0,
                tick: 0,
                client_hash: 0,
                server_hash: 0,
                state: Vec::with_capacity(size),
            })
        });
        Self {
            ticks: vec![u32::MAX; n],
            states: (0..n).map(|_| Vec::with_capacity(size)).collect(),
            spare,
            out: None,
        }
    }

    /// Keeps the state after hash tick `tick` (one of every `every`).
    pub(crate) fn save(&mut self, tick: u32, every: u16, world: &World) {
        let n = self.states.len();
        if n == 0 || self.spare.is_none() {
            return;
        }
        let i = (tick / u32::from(every.max(1))) as usize % n;
        self.ticks[i] = tick;
        world.save_into(&mut self.states[i]);
    }

    /// Fills the dump for `slot` if the state of `tick` is still kept and no dump left yet.
    pub(crate) fn capture(&mut self, slot: u8, tick: u32, client_hash: u64, server_hash: u64) {
        let Some(i) = self.ticks.iter().position(|&t| t == tick) else {
            return;
        };
        let Some(mut d) = self.spare.take() else {
            return;
        };
        d.slot = slot;
        d.tick = tick;
        d.client_hash = client_hash;
        d.server_hash = server_hash;
        d.state.clear();
        d.state.extend_from_slice(&self.states[i]);
        self.out = Some(d);
    }

    pub(crate) fn take(&mut self) -> Option<Box<DesyncState>> {
        self.out.take()
    }
}
