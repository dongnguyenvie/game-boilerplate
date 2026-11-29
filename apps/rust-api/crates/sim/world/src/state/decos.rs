//! Decorative entities: render stress with no rules. Sorted by kind, so each system pass runs over
//! one contiguous range: rocks and trees never move, crates and crystals drift, crystals bob.

use core::ops::Range;

use rb_sim_contract::Kind;
use rb_sim_math::{PI, sin, sin_cos};
use rb_sim_rng::{Pcg32, stream};

use crate::arena::ArenaMap;
use crate::hash::WordSink;

const KINDS: [Kind; 4] = [
    Kind::DecoRock,
    Kind::DecoTree,
    Kind::DecoCrate,
    Kind::DecoCrystal,
];
const ROCKS: usize = 0;
const CRATES: usize = 2;
const CRYSTALS: usize = 3;
/// Percent per kind in `KINDS` order; the rounding remainder goes to rocks.
const MIX: [u32; 4] = [40, 30, 20, 10];
/// Spawn positions keep this far from the arena edge.
const BORDER: f32 = 1.0;
/// A deco's size for the arena edge and the pillars.
pub(crate) const DECO_MARGIN: f32 = 0.5;
const PILLAR_REDRAWS: u32 = 8;
pub(crate) const BOB_BASE: f32 = 0.5;
pub(crate) const BOB_AMPLITUDE: f32 = 0.25;
/// `0xRRGGBBAA`, four per kind in `KINDS` order.
const PALETTES: [[u32; 4]; 4] = [
    [0x8A8D91FF, 0x75787DFF, 0x9C9A93FF, 0x66696EFF],
    [0x3E7C3AFF, 0x4F9144FF, 0x2F6636FF, 0x6BA04BFF],
    [0xB07A3CFF, 0x96652FFF, 0xC68F4EFF, 0x7F5426FF],
    [0x55D6F0FF, 0x9B7BFFFF, 0x5CF2B0FF, 0xF27AD9FF],
];

/// A run of decos of one kind: `start` is an index into the deco arrays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecoRange {
    pub kind: u32,
    pub start: u32,
    pub count: u32,
}

impl DecoRange {
    pub fn indices(&self) -> Range<usize> {
        self.start as usize..(self.start + self.count) as usize
    }
}

#[derive(Clone, Debug)]
pub struct Decos {
    pub count: u32,
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    pub vx: Vec<f32>,
    pub vy: Vec<f32>,
    pub rot: Vec<f32>,
    /// Radians per second.
    pub spin: Vec<f32>,
    /// Crystal bob phase.
    pub phase: Vec<f32>,
    /// Crystal bob speed, radians per second.
    pub bob_w: Vec<f32>,
    pub z: Vec<f32>,
    /// `Kind as u8`.
    pub kind: Vec<u8>,
    pub tint: Vec<u32>,
    /// Rocks, trees, crates, crystals.
    pub ranges: [DecoRange; 4],
}

impl Decos {
    /// The crates and crystals: the only decos that move, one contiguous range.
    pub fn moving(&self) -> Range<usize> {
        self.ranges[CRATES].start as usize..self.count as usize
    }

    pub fn crystals(&self) -> Range<usize> {
        self.ranges[CRYSTALS].indices()
    }

    /// The only place decos draw random numbers. The draw order is part of the world's definition.
    pub(crate) fn new(count: u32, seed: u64, arena: &ArenaMap) -> Self {
        let mut counts = MIX.map(|percent| count * percent / 100);
        counts[ROCKS] += count - counts.iter().sum::<u32>();

        let n = count as usize;
        let mut decos = Self {
            count,
            x: vec![0.0; n],
            y: vec![0.0; n],
            vx: vec![0.0; n],
            vy: vec![0.0; n],
            rot: vec![0.0; n],
            spin: vec![0.0; n],
            phase: vec![0.0; n],
            bob_w: vec![0.0; n],
            z: vec![0.0; n],
            kind: vec![0; n],
            tint: vec![0; n],
            ranges: [DecoRange::default(); 4],
        };

        let mut rng = Pcg32::new(seed, stream::WORLD_INIT);
        let lim = arena.half() - BORDER;
        let mut start = 0;
        for (k, kind) in KINDS.into_iter().enumerate() {
            let range = DecoRange {
                kind: kind as u32,
                start,
                count: counts[k],
            };
            decos.ranges[k] = range;
            start += counts[k];
            for i in range.indices() {
                let mut x = rng.range_f32(-lim, lim);
                let mut y = rng.range_f32(-lim, lim);
                for _ in 0..PILLAR_REDRAWS {
                    if !arena.in_pillar(x, y, DECO_MARGIN) {
                        break;
                    }
                    x = rng.range_f32(-lim, lim);
                    y = rng.range_f32(-lim, lim);
                }
                decos.x[i] = x;
                decos.y[i] = y;
                decos.kind[i] = kind as u8;
                decos.tint[i] = PALETTES[k][rng.below(4) as usize];
                decos.rot[i] = rng.range_f32(-PI, PI);
                if k < CRATES {
                    continue;
                }
                let speed = rng.range_f32(0.2, 1.0);
                let (s, c) = sin_cos(rng.range_f32(-PI, PI));
                decos.vx[i] = c * speed;
                decos.vy[i] = s * speed;
                if k == CRATES {
                    decos.spin[i] = rng.range_f32(-0.5, 0.5);
                } else {
                    decos.spin[i] = rng.range_f32(-2.0, 2.0);
                    decos.bob_w[i] = rng.range_f32(1.0, 3.0);
                    decos.phase[i] = rng.range_f32(-PI, PI);
                    decos.z[i] = BOB_BASE + BOB_AMPLITUDE * sin(decos.phase[i]);
                }
            }
        }
        decos
    }

    /// Copies `other`, which has the same count. No allocation.
    pub(crate) fn copy_from(&mut self, other: &Self) {
        let Self {
            count,
            x,
            y,
            vx,
            vy,
            rot,
            spin,
            phase,
            bob_w,
            z,
            kind,
            tint,
            ranges,
        } = other;
        self.count = *count;
        self.x.copy_from_slice(x);
        self.y.copy_from_slice(y);
        self.vx.copy_from_slice(vx);
        self.vy.copy_from_slice(vy);
        self.rot.copy_from_slice(rot);
        self.spin.copy_from_slice(spin);
        self.phase.copy_from_slice(phase);
        self.bob_w.copy_from_slice(bob_w);
        self.z.copy_from_slice(z);
        self.kind.copy_from_slice(kind);
        self.tint.copy_from_slice(tint);
        self.ranges = *ranges;
    }

    /// Each array; `ranges` follows from `count`.
    pub(crate) fn walk(&self, h: &mut impl WordSink) {
        h.field("decos.x");
        h.floats(&self.x);
        h.field("decos.y");
        h.floats(&self.y);
        h.field("decos.vx");
        h.floats(&self.vx);
        h.field("decos.vy");
        h.floats(&self.vy);
        h.field("decos.rot");
        h.floats(&self.rot);
        h.field("decos.spin");
        h.floats(&self.spin);
        h.field("decos.phase");
        h.floats(&self.phase);
        h.field("decos.bob_w");
        h.floats(&self.bob_w);
        h.field("decos.z");
        h.floats(&self.z);
        h.field("decos.kind");
        h.bytes(&self.kind);
        h.field("decos.tint");
        h.words(&self.tint);
    }
}
