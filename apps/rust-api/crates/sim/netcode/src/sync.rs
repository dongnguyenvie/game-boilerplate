//! The per-client state-sync steps of §5.3.5, world-agnostic: interest (grid) ∩ priority
//! accumulator inside a byte budget, then deltas against what the client holds. Over a reliable
//! ordered transport "accepted by `try_send`" is "acked" (D2): `commit` after an accepted frame
//! makes its records the client's baselines, a refused frame commits nothing.

use rb_sim_contract::Kind;

use crate::delta::{DeltaHeader, DeltaWriter, NO_OWN_ID, REMOVE_BITS};
use crate::error::EncodeError;
use crate::interest::{Grid, select_top};
use crate::quant::{QEntity, QuantConfig};

const NONE: u16 = u16::MAX;
/// The smallest delta record of a changed entity: id, op, five change bits and one 8-bit field.
const MIN_UPSERT_BITS: usize = REMOVE_BITS as usize + 5 + 8;

#[derive(Clone, Copy, Debug)]
pub struct SyncConfig {
    pub quant: QuantConfig,
    /// The area the interest grid covers, world units (outside it: the edge cells).
    pub area_min: [f32; 2],
    pub area_size: [f32; 2],
    /// Grid cell side, world units.
    pub cell: f32,
    /// Replicated ids are `0..max_ids` (≤ 4 096).
    pub max_ids: u16,
    /// Bytes per client per tick, header included.
    pub byte_budget: u32,
    pub view_radius_cells: u16,
    /// An entity out of view for more ticks than this is removed from the client.
    pub hysteresis_ticks: u16,
}

#[derive(Clone, Copy)]
struct Pending {
    entity: QEntity,
    removed: bool,
}

/// What one client holds, and how much each entity is owed. Sized at `new`.
pub struct SyncClientState {
    /// By id; meaningful where `sent`.
    last_sent: Vec<QEntity>,
    sent: Vec<bool>,
    prio: Vec<f32>,
    /// Ticks a sent entity has been outside the view.
    out_for: Vec<u16>,
    /// The records of the frame being sent.
    pending: Vec<Pending>,
}

impl SyncClientState {
    pub fn new(cfg: &SyncConfig) -> Self {
        let n = usize::from(cfg.max_ids);
        let records = (cfg.byte_budget as usize * 8 / REMOVE_BITS as usize + 1).min(n);
        Self {
            last_sent: vec![QEntity::default(); n],
            sent: vec![false; n],
            prio: vec![0.0; n],
            out_for: vec![0; n],
            pending: Vec::with_capacity(records),
        }
    }

    /// The client holds nothing (join, resync).
    pub fn reset(&mut self) {
        self.sent.fill(false);
        self.prio.fill(0.0);
        self.out_for.fill(0);
        self.pending.clear();
    }

    /// The last encoded frame was accepted: its records are now the client's baselines.
    pub fn commit(&mut self) {
        for p in &self.pending {
            let i = usize::from(p.entity.id);
            self.sent[i] = !p.removed;
            self.last_sent[i] = p.entity;
            self.prio[i] = 0.0;
            self.out_for[i] = 0;
        }
        self.pending.clear();
    }

    pub fn holds(&self, id: u16) -> Option<&QEntity> {
        let i = usize::from(id);
        self.sent
            .get(i)
            .copied()
            .unwrap_or(false)
            .then(|| &self.last_sent[i])
    }
}

fn weight(kind: u8) -> f32 {
    if kind == Kind::Player as u8 { 4.0 } else { 2.0 }
}

/// Shared by the clients of one room: the interest grid of the current frame and scratch space.
pub struct SyncEncoder {
    cfg: SyncConfig,
    grid: Grid,
    /// id → index in the current frame.
    index: Vec<u16>,
    /// `seen[id] == stamp`: in the current client's view.
    seen: Vec<u32>,
    stamp: u32,
    scratch: Vec<(f32, u16)>,
}

impl SyncEncoder {
    pub fn new(cfg: SyncConfig) -> Self {
        let q = cfg.quant;
        let s = q.pos_scale;
        let grid = Grid::new(
            [
                (cfg.area_min[0] - q.world_min[0]) * s,
                (cfg.area_min[1] - q.world_min[1]) * s,
            ],
            [cfg.area_size[0] * s, cfg.area_size[1] * s],
            cfg.cell * s,
            u32::from(cfg.max_ids),
        );
        let n = usize::from(cfg.max_ids);
        Self {
            cfg,
            grid,
            index: vec![NONE; n],
            seen: vec![0; n],
            stamp: 0,
            scratch: Vec::with_capacity(n),
        }
    }

    pub fn config(&self) -> &SyncConfig {
        &self.cfg
    }

    /// Once per tick, before the clients. `frame` has one entry per id, ids below `max_ids`
    /// (others are ignored).
    pub fn prepare(&mut self, frame: &[QEntity]) {
        self.index.fill(NONE);
        for (i, e) in frame.iter().enumerate().take(usize::from(NONE)) {
            if let Some(slot) = self.index.get_mut(usize::from(e.id)) {
                *slot = i as u16;
            }
        }
        self.grid.rebuild(frame);
    }

    /// Writes one client's `StateDelta` into `out`: the own entity, removals, then the changed
    /// entities in view by priority until the budget is spent. `center` is the view centre in
    /// quantized units; `frame` is the one given to `prepare`. Call `client.commit()` once the
    /// transport accepts the message.
    pub fn encode(
        &mut self,
        frame: &[QEntity],
        client: &mut SyncClientState,
        header: &DeltaHeader,
        center: [u32; 2],
        out: &mut [u8],
    ) -> Result<usize, EncodeError> {
        client.pending.clear();
        let budget = self.cfg.byte_budget;
        let mut w = DeltaWriter::new(out, header, budget);

        // 1. Candidates: the cells around the view centre, and the own entity.
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.seen.fill(0);
            self.stamp = 1;
        }
        let stamp = self.stamp;
        let seen = &mut self.seen;
        self.grid.query(center, self.cfg.view_radius_cells, |id| {
            if let Some(s) = seen.get_mut(usize::from(id)) {
                *s = stamp;
            }
        });
        let own = (header.own_id != NO_OWN_ID)
            .then(|| usize::from(header.own_id))
            .filter(|&i| i < self.index.len() && self.index[i] != NONE);
        if let Some(i) = own {
            self.seen[i] = stamp;
        }

        // 2. The own entity goes first: no burst of removals can crowd it out.
        if let Some(i) = own {
            put(&mut w, client, &frame[usize::from(self.index[i])]);
        }

        // 3. Removals: destroyed, or out of view past the hysteresis.
        for i in 0..self.index.len() {
            if !client.sent[i] {
                continue;
            }
            let gone = if self.index[i] == NONE {
                true
            } else if self.seen[i] == stamp {
                client.out_for[i] = 0;
                false
            } else {
                client.out_for[i] = client.out_for[i].saturating_add(1);
                client.out_for[i] > self.cfg.hysteresis_ticks
            };
            if gone && w.remove(i as u16) {
                client.pending.push(Pending {
                    entity: client.last_sent[i],
                    removed: true,
                });
            }
        }

        // 4. The changed entities in view gain priority; the highest are written.
        let cell = self.grid.cell_size();
        self.scratch.clear();
        for e in frame {
            let i = usize::from(e.id);
            if i >= self.index.len() || self.seen[i] != stamp || own == Some(i) {
                continue;
            }
            if client.sent[i] && client.last_sent[i] == *e {
                client.prio[i] = 0.0;
                continue;
            }
            let dist = e.x.abs_diff(center[0]).max(e.y.abs_diff(center[1])) as f32 / cell;
            client.prio[i] += weight(e.kind) / (1.0 + dist);
            self.scratch.push((client.prio[i], e.id));
        }
        let fit = budget as usize * 8 / MIN_UPSERT_BITS + 1;
        for &(_, id) in select_top(&mut self.scratch, fit) {
            // A record that does not fit is skipped: a smaller one may still.
            let at = usize::from(self.index[usize::from(id)]);
            put(&mut w, client, &frame[at]);
        }
        w.finish()
    }
}

/// Writes `cur` against the client's baseline when it changed and fits.
fn put(w: &mut DeltaWriter<'_>, client: &mut SyncClientState, cur: &QEntity) {
    let i = usize::from(cur.id);
    let base = client.sent[i].then(|| &client.last_sent[i]);
    if base != Some(cur) && client.pending.len() < client.pending.capacity() && w.entity(cur, base)
    {
        client.pending.push(Pending {
            entity: *cur,
            removed: false,
        });
    }
}
