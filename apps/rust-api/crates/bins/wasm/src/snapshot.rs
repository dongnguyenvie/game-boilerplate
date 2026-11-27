//! Culls and packs the world into the slot image: header, pose block, meta block, stats.
//! `seq_begin` and the trailer stay 0: the JS writer owns them.

#[cfg(feature = "net")]
use rb_sim_contract::player_flags;
use rb_sim_contract::{
    FrameHeader, Kind, Layout, MAX_PLAYERS, Meta, PlayerStats, Pose, RENDER_CONTRACT_VERSION,
    SlotLayout, StatsHead, meta_flags, registry,
};
use rb_sim_math::atan2;
#[cfg(feature = "net")]
use rb_sim_netcode::client::Replica;
use rb_sim_world::World;

use crate::statics::{deco_base, word};

const PLAYERS: usize = MAX_PLAYERS as usize;
const POSE: usize = Pose::WORDS as usize;
const META: usize = Meta::WORDS as usize;
/// Projectiles fly at this height.
const PROJECTILE_Z: f32 = 0.5;
/// `0xRRGGBBAA` per player; projectiles take their owner's.
const PLAYER_TINT: [u32; PLAYERS] = [
    0xF2C14EFF, 0xE4572EFF, 0x4C9BE8FF, 0x76B041FF, 0xB45EE8FF, 0x2EC4B6FF, 0xF7768EFF, 0xA0A4ABFF,
];

/// Camera rect in world units, margin included.
#[derive(Clone, Copy, Debug)]
pub struct CullRect {
    pub cx: f32,
    pub cy: f32,
    pub half_w: f32,
    pub half_h: f32,
}

impl CullRect {
    #[inline]
    fn contains(&self, x: f32, y: f32) -> bool {
        (x - self.cx).abs() <= self.half_w && (y - self.cy).abs() <= self.half_h
    }
}

pub struct SnapshotWriter {
    layout: SlotLayout,
    /// Projectile heading, computed on the spawn tick only (velocity never changes in flight).
    proj_rot: Vec<f32>,
    deco_base: u32,
    /// State sync: per slot, the generation shown by the last `write_replica` plus 1 (0: not
    /// shown), to mark teleports.
    #[cfg(feature = "net")]
    shown: Vec<u16>,
}

#[inline]
fn put_pose(pose: &mut [u32], slot: usize, x: f32, y: f32, z: f32, rot: f32) {
    let at = slot * POSE;
    pose[at] = x.to_bits();
    pose[at + 1] = y.to_bits();
    pose[at + 2] = z.to_bits();
    pose[at + 3] = rot.to_bits();
}

/// The pose and meta blocks of the slot image, as words.
fn blocks<'a>(layout: &SlotLayout, snap: &'a mut [u32]) -> (&'a mut [u32], &'a mut [u32]) {
    let pose_at = (layout.pose_offset / 4) as usize;
    let meta_at = (layout.meta_offset / 4) as usize;
    let n = layout.instance_cap as usize;
    let (_, rest) = snap.split_at_mut(pose_at);
    let (pose, rest) = rest.split_at_mut(meta_at - pose_at);
    (pose, &mut rest[..n * META])
}

#[inline]
fn vis(on: bool) -> u32 {
    if on { meta_flags::VISIBLE } else { 0 }
}

impl SnapshotWriter {
    /// Allocates. Writes the parts of `snap` that never change: header constants, every slot's
    /// kind and tint, and the poses of the decos that never move.
    pub fn new(world: &World, layout: SlotLayout, snap: &mut [u32]) -> Self {
        let w = Self {
            layout,
            proj_rot: vec![0.0; world.projectiles().cap as usize],
            deco_base: deco_base(world),
            #[cfg(feature = "net")]
            shown: vec![0; PLAYERS + world.projectiles().cap as usize],
        };
        snap.fill(0);
        snap[word!(FrameHeader, contract_version)] = RENDER_CONTRACT_VERSION;
        snap[word!(FrameHeader, fingerprint_lo)] = registry::fingerprint_lo();
        snap[word!(FrameHeader, fingerprint_hi)] = registry::fingerprint_hi();
        snap[word!(FrameHeader, tick_hz)] = world.tick_hz();
        snap[word!(FrameHeader, instance_cap)] = layout.instance_cap;
        snap[word!(FrameHeader, pose_offset)] = layout.pose_offset;
        snap[word!(FrameHeader, meta_offset)] = layout.meta_offset;
        snap[word!(FrameHeader, stats_offset)] = layout.stats_offset;
        snap[word!(FrameHeader, slot_bytes)] = layout.slot_bytes;

        let (pose, meta) = blocks(&layout, snap);
        let set_meta = |meta: &mut [u32], slot: usize, kind: u32, tint: u32| {
            meta[slot * META + word!(Meta, kind)] = kind;
            meta[slot * META + word!(Meta, tint)] = tint;
        };
        for p in 0..PLAYERS {
            set_meta(meta, p, Kind::Player as u32, PLAYER_TINT[p]);
        }
        for i in 0..world.projectiles().cap as usize {
            set_meta(meta, PLAYERS + i, Kind::Projectile as u32, PLAYER_TINT[0]);
        }
        let d = world.decos();
        let base = w.deco_base as usize;
        for i in 0..d.count as usize {
            set_meta(meta, base + i, u32::from(d.kind[i]), d.tint[i]);
            put_pose(pose, base + i, d.x[i], d.y[i], d.z[i], d.rot[i]);
        }
        w
    }

    /// Packs one snapshot. No allocation; never touches the world, so culling cannot change the
    /// state hash.
    pub fn write(
        &mut self,
        world: &World,
        snap: &mut [u32],
        cull: CullRect,
        flags: u32,
        static_version: u32,
    ) {
        let mut visible = 0u32;
        let deco_base = self.deco_base as usize;
        let proj_rot = &mut self.proj_rot;
        let (pose, meta) = blocks(&self.layout, snap);
        let mf = word!(Meta, flags);
        let mt = word!(Meta, tint);

        // Players.
        let pl = world.players();
        for p in 0..PLAYERS {
            put_pose(pose, p, pl.x[p], pl.y[p], 0.0, pl.aim[p]);
            let on = pl.is_connected(p) && pl.is_alive(p) && cull.contains(pl.x[p], pl.y[p]);
            visible += u32::from(on);
            let tp = if pl.teleport & (1 << p) != 0 {
                meta_flags::TELEPORT
            } else {
                0
            };
            meta[p * META + mf] =
                vis(on) | tp | (u32::from(pl.generation[p]) << meta_flags::GEN_SHIFT);
        }

        // Projectiles.
        let pr = world.projectiles();
        for i in 0..pr.cap as usize {
            let slot = PLAYERS + i;
            let live = pr.life[i] > 0;
            let spawned = pr.teleport[i] == 1;
            if spawned {
                proj_rot[i] = atan2(pr.vy[i], pr.vx[i]);
                meta[slot * META + mt] = PLAYER_TINT[pr.owner[i] as usize % PLAYERS];
            }
            let mut on = false;
            if live {
                put_pose(pose, slot, pr.x[i], pr.y[i], PROJECTILE_Z, proj_rot[i]);
                on = cull.contains(pr.x[i], pr.y[i]);
            }
            visible += u32::from(on);
            let tp = if spawned { meta_flags::TELEPORT } else { 0 };
            meta[slot * META + mf] =
                vis(on) | tp | (u32::from(pr.generation[i]) << meta_flags::GEN_SHIFT);
        }

        // Decos: rocks and trees only change visibility; crates and crystals move.
        let d = world.decos();
        let moving = d.moving();
        for i in 0..moving.start {
            let on = cull.contains(d.x[i], d.y[i]);
            visible += u32::from(on);
            meta[(deco_base + i) * META + mf] = vis(on);
        }
        for i in moving {
            let slot = deco_base + i;
            put_pose(pose, slot, d.x[i], d.y[i], d.z[i], d.rot[i]);
            let on = cull.contains(d.x[i], d.y[i]);
            visible += u32::from(on);
            meta[slot * META + mf] = vis(on);
        }

        // Header.
        let tick = world.tick_count();
        snap[word!(FrameHeader, tick)] = tick;
        snap[word!(FrameHeader, sim_time)] = (tick as f32 * world.dt()).to_bits();
        snap[word!(FrameHeader, visible_count)] = visible;
        snap[word!(FrameHeader, static_version)] = static_version;
        snap[word!(FrameHeader, flags)] = flags;

        // Stats.
        let s = (self.layout.stats_offset / 4) as usize;
        snap[s + word!(StatsHead, entity_total)] = MAX_PLAYERS + pr.live + d.count;
        snap[s + word!(StatsHead, projectile_count)] = pr.live;
        snap[s + word!(StatsHead, cmds_rejected)] = world.cmds_rejected();
        snap[s + word!(StatsHead, events_dropped)] = world.events_dropped();
        let ps = s + StatsHead::WORDS as usize;
        for p in 0..PLAYERS {
            let at = ps + p * PlayerStats::WORDS as usize;
            snap[at + word!(PlayerStats, hp)] = pl.hp[p];
            snap[at + word!(PlayerStats, kills)] = pl.kills[p];
            snap[at + word!(PlayerStats, deaths)] = pl.deaths[p];
            snap[at + word!(PlayerStats, respawn_ticks)] = pl.respawn[p];
            snap[at + word!(PlayerStats, flags)] = pl.flags[p];
        }
    }

    /// Packs a state-sync frame: every replicated entity at `render_q8` (slot = replicated id).
    /// `tick` is the client's local tick. Kills and deaths are not replicated. No allocation.
    #[cfg(feature = "net")]
    #[allow(clippy::too_many_arguments)]
    pub fn write_replica(
        &mut self,
        replica: &Replica,
        render_q8: u32,
        tick: u32,
        tick_hz: u32,
        snap: &mut [u32],
        cull: CullRect,
        flags: u32,
        static_version: u32,
    ) {
        let mut visible = 0u32;
        let mut projectiles = 0u32;
        let mut hp = [0u32; PLAYERS];
        let mut player_state = [0u32; PLAYERS];
        let proj_rot = &mut self.proj_rot;
        let (pose, meta) = blocks(&self.layout, snap);
        let mf = word!(Meta, flags);
        let mt = word!(Meta, tint);
        for (slot, shown) in self.shown.iter_mut().enumerate() {
            let Some(e) = replica.sample(slot, render_q8) else {
                *shown = 0;
                meta[slot * META + mf] = 0;
                continue;
            };
            let spawned = *shown != u16::from(e.generation) + 1;
            *shown = u16::from(e.generation) + 1;
            let (z, rot, alive) = if slot < PLAYERS {
                hp[slot] = u32::from(e.hp);
                player_state[slot] = u32::from(e.flags);
                let alive = u32::from(e.flags) & player_flags::ALIVE != 0;
                (0.0, e.rot, alive)
            } else {
                projectiles += 1;
                // Velocity never changes in flight: the heading is computed once.
                if spawned {
                    proj_rot[slot - PLAYERS] = atan2(e.vy, e.vx);
                    // A projectile's flags carry its owner.
                    meta[slot * META + mt] = PLAYER_TINT[usize::from(e.flags) % PLAYERS];
                }
                (PROJECTILE_Z, proj_rot[slot - PLAYERS], true)
            };
            put_pose(pose, slot, e.x, e.y, z, rot);
            let on = alive && cull.contains(e.x, e.y);
            visible += u32::from(on);
            let tp = if spawned { meta_flags::TELEPORT } else { 0 };
            meta[slot * META + mf] =
                vis(on) | tp | (u32::from(e.generation) << meta_flags::GEN_SHIFT);
        }

        snap[word!(FrameHeader, tick)] = tick;
        snap[word!(FrameHeader, sim_time)] = (tick as f32 / tick_hz.max(1) as f32).to_bits();
        snap[word!(FrameHeader, visible_count)] = visible;
        snap[word!(FrameHeader, static_version)] = static_version;
        snap[word!(FrameHeader, flags)] = flags;

        let s = (self.layout.stats_offset / 4) as usize;
        snap[s + word!(StatsHead, entity_total)] = MAX_PLAYERS + projectiles;
        snap[s + word!(StatsHead, projectile_count)] = projectiles;
        let ps = s + StatsHead::WORDS as usize;
        for p in 0..PLAYERS {
            let at = ps + p * PlayerStats::WORDS as usize;
            snap[at + word!(PlayerStats, hp)] = hp[p];
            snap[at + word!(PlayerStats, flags)] = player_state[p];
        }
    }
}
