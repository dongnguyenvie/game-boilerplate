//! State-sync quantization (§4.6): world floats ↔ the integers on the wire. Both sides compare
//! quantized values, so "unchanged" means "the same bits".

use rb_sim_contract::{Kind, MAX_PLAYERS};
use rb_sim_world::{PLAYERS, World};

const TAU: f32 = core::f32::consts::TAU;

/// One replicated entity, quantized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QEntity {
    pub id: u16,
    pub generation: u8,
    pub kind: u8,
    pub x: u32,
    pub y: u32,
    pub vx: i16,
    pub vy: i16,
    pub rot: u16,
    pub hp: u8,
    /// Players: `player_flags` (low 8 bits). Projectiles: the owner slot.
    pub flags: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuantConfig {
    pub world_min: [f32; 2],
    /// Position steps per world unit.
    pub pos_scale: f32,
    pub pos_bits: u8,
    pub vel_scale: f32,
    pub vel_bits: u8,
    pub rot_bits: u8,
    pub id_bits: u8,
}

impl QuantConfig {
    /// §4.6: a 4 096-unit world centred on the origin, 1/64 unit positions, 1/16 u/s velocities.
    pub const DEFAULT: QuantConfig = QuantConfig {
        world_min: [-2048.0, -2048.0],
        pos_scale: 64.0,
        pos_bits: 18,
        vel_scale: 16.0,
        vel_bits: 12,
        rot_bits: 10,
        id_bits: 12,
    };

    /// World units → quantized position, clamped to the field.
    #[inline]
    pub fn pos(&self, p: f32, axis: usize) -> u32 {
        let max = (1u32 << self.pos_bits) - 1;
        // f32 → int `as` saturates (NaN → 0).
        (((p - self.world_min[axis]) * self.pos_scale).round() as u32).min(max)
    }

    /// World units per second → quantized velocity, clamped to the zigzag range.
    #[inline]
    pub fn vel(&self, v: f32) -> i16 {
        let half = 1i32 << (self.vel_bits - 1);
        ((v * self.vel_scale).round() as i32).clamp(-half, half - 1) as i16
    }

    #[inline]
    pub fn rot(&self, rot: f32) -> u16 {
        let steps = 1i32 << self.rot_bits;
        (((rot / TAU * steps as f32).round() as i32) & (steps - 1)) as u16
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub fn quantize_one(
    id: u16,
    generation: u8,
    kind: u8,
    pos: [f32; 2],
    vel: [f32; 2],
    rot: f32,
    hp: u8,
    flags: u8,
    q: &QuantConfig,
) -> QEntity {
    QEntity {
        id,
        generation,
        kind,
        x: q.pos(pos[0], 0),
        y: q.pos(pos[1], 1),
        vx: q.vel(vel[0]),
        vy: q.vel(vel[1]),
        rot: q.rot(rot),
        hp,
        flags,
    }
}

/// A dequantized entity, for rendering.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EntityView {
    pub id: u16,
    pub generation: u8,
    pub kind: u8,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    /// Radians, `0..τ`.
    pub rot: f32,
    pub hp: u8,
    pub flags: u8,
}

#[inline]
pub fn dequantize(e: &QEntity, q: &QuantConfig) -> EntityView {
    EntityView {
        id: e.id,
        generation: e.generation,
        kind: e.kind,
        x: e.x as f32 / q.pos_scale + q.world_min[0],
        y: e.y as f32 / q.pos_scale + q.world_min[1],
        vx: f32::from(e.vx) / q.vel_scale,
        vy: f32::from(e.vy) / q.vel_scale,
        rot: f32::from(e.rot) * (TAU / (1u32 << q.rot_bits) as f32),
        hp: e.hp,
        flags: e.flags,
    }
}

/// Replicated ids of a world: players `0..8`, projectile slot `i` at `8 + i`.
pub const fn sync_ids(projectile_cap: u32) -> u32 {
    MAX_PLAYERS + projectile_cap
}

/// The connected players, then the live projectiles, in ascending id order. Clears `out`; it
/// does not grow past `sync_ids(cap)`, which the caller reserves once. A projectile's `rot` is 0
/// (its heading follows from its velocity).
pub fn fill_qframe(world: &World, q: &QuantConfig, out: &mut Vec<QEntity>) {
    out.clear();
    let pl = world.players();
    for p in 0..PLAYERS {
        if !pl.is_connected(p) {
            continue;
        }
        out.push(quantize_one(
            p as u16,
            pl.generation[p] as u8,
            Kind::Player as u8,
            [pl.x[p], pl.y[p]],
            [pl.vx[p], pl.vy[p]],
            pl.aim[p],
            pl.hp[p].min(255) as u8,
            pl.flags[p] as u8,
            q,
        ));
    }
    let pr = world.projectiles();
    for i in 0..pr.cap as usize {
        if pr.life[i] == 0 {
            continue;
        }
        out.push(quantize_one(
            (PLAYERS + i) as u16,
            pr.generation[i] as u8,
            Kind::Projectile as u8,
            [pr.x[i], pr.y[i]],
            [pr.vx[i], pr.vy[i]],
            0.0,
            0,
            pr.owner[i],
            q,
        ));
    }
}
