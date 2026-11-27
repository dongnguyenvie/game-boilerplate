//! The state-sync client (§5.10.4): the last value of every entity (the delta baselines, D2) and
//! a short history per id, rendered a little in the past by interpolation. No prediction.

use crate::delta::{DeltaHeader, DeltaReader, NO_OWN_ID, Record};
use crate::error::DecodeError;
use crate::quant::{EntityView, QEntity, QuantConfig, dequantize};

const HISTORY: usize = 16;
/// Unchanged entities are not sent, so two entries far apart mean "still, then moved": the
/// interpolation spans at most this many ticks.
const MAX_SPAN: u32 = 4;

#[derive(Clone, Copy, Default)]
struct Entry {
    tick: u32,
    alive: bool,
    entity: QEntity,
}

pub struct Replica {
    quant: QuantConfig,
    last: Vec<QEntity>,
    present: Vec<bool>,
    /// `HISTORY` entries per id.
    history: Vec<Entry>,
    /// Per id: the next write position and the filled count.
    head: Vec<u8>,
    len: Vec<u8>,
    newest: u32,
    own_id: u16,
}

impl Replica {
    pub fn new(quant: QuantConfig, max_ids: u16) -> Self {
        let n = usize::from(max_ids);
        Self {
            quant,
            last: vec![QEntity::default(); n],
            present: vec![false; n],
            history: vec![Entry::default(); n * HISTORY],
            head: vec![0; n],
            len: vec![0; n],
            newest: 0,
            own_id: NO_OWN_ID,
        }
    }

    pub fn max_ids(&self) -> usize {
        self.last.len()
    }

    /// The tick of the newest applied snapshot.
    pub fn newest_tick(&self) -> u32 {
        self.newest
    }

    pub fn own_id(&self) -> u16 {
        self.own_id
    }

    /// Forgets everything: the server restarts from full records.
    pub fn reset(&mut self) {
        self.present.fill(false);
        self.head.fill(0);
        self.len.fill(0);
        self.newest = 0;
        self.own_id = NO_OWN_ID;
    }

    /// Applies one `StateDelta`. No allocation. After an error the replica may hold part of the
    /// message: ask for a resync.
    pub fn apply(&mut self, msg: &[u8]) -> Result<DeltaHeader, DecodeError> {
        let (header, mut reader) = DeltaReader::new(msg)?;
        loop {
            let (last, present) = (&self.last, &self.present);
            let base = |id: u16| {
                let i = usize::from(id);
                present.get(i).copied().unwrap_or(false).then(|| last[i])
            };
            let Some(record) = reader.next(base)? else {
                break;
            };
            let (i, alive) = match record {
                Record::Upsert(e) => (usize::from(e.id), Some(e)),
                Record::Remove(id) => (usize::from(id), None),
            };
            if i >= self.last.len() {
                return Err(DecodeError::BadValue);
            }
            self.present[i] = alive.is_some();
            if let Some(e) = alive {
                self.last[i] = e;
            }
            let at = i * HISTORY + usize::from(self.head[i]);
            self.history[at] = Entry {
                tick: header.tick,
                alive: alive.is_some(),
                entity: self.last[i],
            };
            self.head[i] = (self.head[i] + 1) % HISTORY as u8;
            self.len[i] = (self.len[i] + 1).min(HISTORY as u8);
        }
        self.newest = self.newest.max(header.tick);
        self.own_id = header.own_id;
        Ok(header)
    }

    /// The `back`-th newest entry of id `i` (0 = newest).
    fn entry(&self, i: usize, back: usize) -> &Entry {
        let at = (usize::from(self.head[i]) + HISTORY - 1 - back) % HISTORY;
        &self.history[i * HISTORY + at]
    }

    /// Entity `i` at `tick_q8` (tick × 256), or `None` when it does not exist then.
    pub fn sample(&self, i: usize, tick_q8: u32) -> Option<EntityView> {
        let len = usize::from(*self.len.get(i)?);
        let q8 = |tick: u32| u64::from(tick) << 8;
        let t = u64::from(tick_q8);
        let mut after: Option<&Entry> = None;
        for back in 0..len {
            let a = self.entry(i, back);
            if q8(a.tick) > t {
                after = Some(a);
                continue;
            }
            if !a.alive {
                return None;
            }
            let from = dequantize(&a.entity, &self.quant);
            let Some(b) = after.filter(|b| b.alive && b.entity.generation == a.entity.generation)
            else {
                return Some(from);
            };
            let start = q8(a.tick.max(b.tick.saturating_sub(MAX_SPAN)));
            if t <= start {
                return Some(from);
            }
            let f = (t - start) as f32 / (q8(b.tick) - start).max(1) as f32;
            return Some(lerp(&from, &dequantize(&b.entity, &self.quant), f.min(1.0)));
        }
        // Older than all of the history: the oldest value if entries were overwritten, else the
        // entity has not appeared yet.
        let oldest = after.filter(|e| len == HISTORY && e.alive)?;
        Some(dequantize(&oldest.entity, &self.quant))
    }
}

fn lerp(a: &EntityView, b: &EntityView, f: f32) -> EntityView {
    const TAU: f32 = core::f32::consts::TAU;
    let mix = |x: f32, y: f32| x + (y - x) * f;
    // The short way around.
    let mut turn = b.rot - a.rot;
    if turn > TAU / 2.0 {
        turn -= TAU;
    } else if turn < -TAU / 2.0 {
        turn += TAU;
    }
    EntityView {
        x: mix(a.x, b.x),
        y: mix(a.y, b.y),
        vx: mix(a.vx, b.vx),
        vy: mix(a.vy, b.vy),
        rot: a.rot + turn * f,
        ..*a
    }
}
