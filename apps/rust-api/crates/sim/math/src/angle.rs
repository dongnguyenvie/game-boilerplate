//! Angles in radians and their u16 turn-fraction form (the wire and command format).

use crate::{PI, TAU};

const U16_TO_RAD: f32 = TAU / 65536.0;
const RAD_TO_U16: f32 = 65536.0 / TAU;

/// Wraps into (-PI, PI]. `rem_euclid` is built on fmod, which is exact in IEEE, so it is
/// deterministic. An angle already in range comes back unchanged.
#[inline]
pub fn wrap_angle(a: f32) -> f32 {
    if a > -PI && a <= PI {
        return a;
    }
    let r = PI - (PI - a).rem_euclid(TAU);
    // rem_euclid may round up to TAU, which would give exactly -PI.
    if r <= -PI { PI } else { r }
}

/// Shortest signed difference `b - a`, in (-PI, PI].
#[inline]
pub fn angle_diff(a: f32, b: f32) -> f32 {
    wrap_angle(b - a)
}

/// u16 turn fraction to radians in [0, TAU).
#[inline]
pub fn angle_from_u16(q: u16) -> f32 {
    f32::from(q) * U16_TO_RAD
}

/// Radians to a u16 turn fraction (truncating). NaN gives 0.
#[inline]
pub fn angle_to_u16(a: f32) -> u16 {
    ((a.rem_euclid(TAU) * RAD_TO_U16) as u32 & 0xFFFF) as u16
}
