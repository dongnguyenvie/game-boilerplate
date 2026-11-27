//! State-sync publish (§5.3.5). The encoder is `rb_sim_netcode::SyncEncoder`; the room only
//! feeds it: one quantized frame per tick, one baseline state and view centre per slot.
//! Alloc-free after `new`.

use rb_sim_netcode::{
    DELTA_HEADER, DeltaHeader, MsgTag, NO_OWN_ID, NetMode, QEntity, QuantConfig, SyncClientState,
    SyncConfig, SyncEncoder, fill_qframe, sync_ids,
};
use rb_sim_world::{PLAYERS, World};

use crate::config::ModeSpec;
use crate::relay_mode::{Sent, Shared};
use crate::room::{PublishReport, Room};

/// The interest grid covers the arena with a margin, world units.
const AREA_HALF: f32 = 64.0;
const CELL: f32 = 4.0;
/// The smallest budget that still carries a few records.
const MIN_BUDGET: u32 = 64;

pub(crate) struct SyncState {
    encoder: SyncEncoder,
    frame: Vec<QEntity>,
    clients: [SyncClientState; PLAYERS],
    /// Per slot: the last view centre (a slot without an avatar keeps it).
    centers: [[u32; 2]; PLAYERS],
}

impl SyncState {
    /// `None` for a relay mode. Allocates (`Room::new`).
    pub fn for_mode(mode: &ModeSpec, projectile_cap: u32) -> Option<Box<SyncState>> {
        if mode.net != NetMode::StateSync {
            return None;
        }
        let quant = QuantConfig::DEFAULT;
        let ids = sync_ids(projectile_cap);
        let cfg = SyncConfig {
            quant,
            area_min: [-AREA_HALF; 2],
            area_size: [2.0 * AREA_HALF; 2],
            cell: CELL,
            max_ids: ids as u16,
            byte_budget: mode
                .byte_budget
                .clamp(MIN_BUDGET, MsgTag::StateDelta.max_size() as u32),
            view_radius_cells: mode.view_radius_cells,
            // 0.5 s.
            hysteresis_ticks: (mode.world.tick_hz / 2) as u16,
        };
        let middle = [quant.pos(0.0, 0), quant.pos(0.0, 1)];
        Some(Box::new(SyncState {
            clients: core::array::from_fn(|_| SyncClientState::new(&cfg)),
            encoder: SyncEncoder::new(cfg),
            frame: Vec::with_capacity(ids as usize),
            centers: [middle; PLAYERS],
        }))
    }

    /// Quantizes the world once for all clients of this tick.
    pub fn prepare(&mut self, world: &World) {
        let quant = self.encoder.config().quant;
        fill_qframe(world, &quant, &mut self.frame);
        self.encoder.prepare(&self.frame);
    }
}

impl Room {
    /// A new or resyncing client gets `Welcome` and starts from nothing; then one `StateDelta`
    /// per tick against what it already holds.
    pub(crate) fn publish_sync(
        &mut self,
        sync: &mut SyncState,
        s: usize,
        t: u32,
        shared: &mut Shared,
        rep: &mut PublishReport,
    ) {
        if self.players[s].needs_state {
            // No `StateChunk`s: the first deltas carry full records. A resync gets a Welcome
            // too, which tells the client to drop its replica.
            let mut welcome = self.welcome(s, t, t);
            welcome.state_len = 0;
            let own = welcome.roster[s];
            welcome.roster = Default::default();
            welcome.roster[0] = own;
            welcome.roster_len = 1;
            match self.send_control(s, &welcome, rep) {
                Sent::Ok => {
                    sync.clients[s].reset();
                    let p = &mut self.players[s];
                    p.needs_state = false;
                    p.welcome_pending = false;
                    p.xfer = None;
                }
                Sent::Full | Sent::Closed => return,
            }
        }

        // `Ended` before the Ending ticks' deltas once the end tick's delta is out (see
        // `publish_one`): a delta per tick would otherwise take every slot a slow writer frees.
        if self
            .ended_due(s)
            .is_some_and(|end| self.players[s].sent_upto >= end)
        {
            self.send_ended(s, shared, rep);
        }

        let own_id = match sync.frame.iter().find(|e| usize::from(e.id) == s) {
            Some(e) => {
                sync.centers[s] = [e.x, e.y];
                s as u16
            }
            None => NO_OWN_ID,
        };
        let p = &self.players[s];
        let header = DeltaHeader {
            tick: t,
            ack_input_tick: p.buffer.newest,
            lead_100us: p.lead.lead_100us(),
            own_id,
            count: 0,
        };
        let budget = sync.encoder.config().byte_budget as usize;
        let center = sync.centers[s];
        let SyncState {
            encoder,
            frame,
            clients,
            ..
        } = sync;
        let client = &mut clients[s];
        let message = self.arena.frame(budget.max(DELTA_HEADER), |out| {
            encoder.encode(frame, client, &header, center, out)
        });
        let Ok(message) = message else { return };
        match self.send(s, t, message, rep) {
            Sent::Ok => {
                // D2: accepted is acked, the records are the new baselines.
                sync.clients[s].commit();
                self.players[s].sent_upto = t;
            }
            // Nothing is committed: the changes and their priorities carry over.
            Sent::Full => return,
            Sent::Closed => return,
        }
        self.send_ended(s, shared, rep);
    }
}
