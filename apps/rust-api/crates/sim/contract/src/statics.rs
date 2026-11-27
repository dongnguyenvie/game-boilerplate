//! The static region, written once per `static_version`: `[StaticHeader][walls][spawns][ranges]`.

use crate::Layout;

pub const STATIC_WALL_CAP: u32 = 16;
pub const STATIC_SPAWN_CAP: u32 = 16;
pub const STATIC_RANGE_CAP: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct StaticHeader {
    pub version: u32,
    pub arena_half: f32,
    pub wall_count: u32,
    pub spawn_count: u32,
    pub range_count: u32,
    /// Bytes from the start of the static region, like the next two.
    pub wall_offset: u32,
    pub spawn_offset: u32,
    pub range_offset: u32,
}

/// An axis-aligned box on the ground plane; its height is the renderer's choice.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct Wall {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct SpawnPoint {
    pub x: f32,
    pub y: f32,
    pub rot: f32,
    pub reserved: u32,
}

/// A run of instance slots of one [`crate::Kind`]; ranges are listed in draw order.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct RangeDesc {
    pub kind: u32,
    pub start: u32,
    pub count: u32,
    pub reserved: u32,
}
