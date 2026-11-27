//! One snapshot slot: `[FrameHeader][Pose; cap][Meta; cap][StatsHead][PlayerStats; 8][pad][Trailer]`.
//! `pose[i]` and `meta[i]` describe the same stable instance slot.

use crate::Layout;

/// 64 bytes at byte 0 of a slot.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct FrameHeader {
    /// Written by the JS writer with Atomics; Rust leaves 0.
    pub seq_begin: u32,
    pub contract_version: u32,
    pub fingerprint_lo: u32,
    pub fingerprint_hi: u32,
    pub tick: u32,
    /// Debug only: TypeScript interpolates on `tick * 1/tick_hz`.
    pub sim_time: f32,
    pub tick_hz: u32,
    pub instance_cap: u32,
    pub visible_count: u32,
    /// Bytes from the slot start, like the next two.
    pub pose_offset: u32,
    pub meta_offset: u32,
    pub stats_offset: u32,
    pub static_version: u32,
    /// [`header_flags`].
    pub flags: u32,
    /// The whole slot with its trailer, a multiple of `SLOT_ALIGN`.
    pub slot_bytes: u32,
    pub reserved: u32,
}

/// Sim x/y is the ground plane, z the height.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct Pose {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub rot: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct Meta {
    pub kind: u32,
    pub anim: u32,
    /// `0xRRGGBBAA`.
    pub tint: u32,
    /// [`meta_flags`].
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct StatsHead {
    pub entity_total: u32,
    pub projectile_count: u32,
    pub cmds_rejected: u32,
    pub events_dropped: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct PlayerStats {
    pub hp: u32,
    pub kills: u32,
    pub deaths: u32,
    pub respawn_ticks: u32,
    /// [`player_flags`].
    pub flags: u32,
    pub reserved0: u32,
    pub reserved1: u32,
    pub reserved2: u32,
}

/// The last 4 bytes of a slot, written after the body.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct Trailer {
    pub seq_end: u32,
}

/// `Meta.flags`.
pub mod meta_flags {
    pub const VISIBLE: u32 = 1 << 0;
    /// Set on the tick a slot jumps (spawn, respawn, reuse): do not interpolate into it.
    pub const TELEPORT: u32 = 1 << 1;
    /// Bits 16..31: the slot generation, a wrapping u16 bumped with every `TELEPORT`.
    pub const GEN_SHIFT: u32 = 16;
    pub const GEN_MASK: u32 = 0xFFFF_0000;
}

/// `FrameHeader.flags`.
pub mod header_flags {
    pub const RESYNC: u32 = 1 << 0;
    pub const PAUSED: u32 = 1 << 1;
}

/// `PlayerStats.flags`.
pub mod player_flags {
    pub const CONNECTED: u32 = 1;
    pub const BOT: u32 = 2;
    pub const ALIVE: u32 = 4;
    pub const INVULN: u32 = 8;
}
