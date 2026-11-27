//! One-shot events of a tick, the element of the event ring.

use crate::{ContractEnum, Layout};

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct Event {
    /// [`EventKind`].
    pub kind: u32,
    /// The tick count of the snapshot that first shows the event (`FrameHeader.tick`).
    pub tick: u32,
    pub x: f32,
    pub y: f32,
    /// The acting player (the shooter for `Hit` and `Kill`, the player for `Fire` and `Respawn`).
    pub a: u32,
    /// The target player for `Hit` and `Kill`, else 0.
    pub b: u32,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, ContractEnum)]
pub enum EventKind {
    Fire = 1,
    Hit = 2,
    Kill = 3,
    Respawn = 4,
}
