//! Deterministic math: transcendental functions through libm, so native and wasm32 agree (spec §8).

mod angle;
mod exp;
mod trig;
mod vec2;

pub use angle::{angle_diff, angle_from_u16, angle_to_u16, wrap_angle};
pub use exp::{exp, exp2, ln, log2, powf, sqrt};
pub use trig::{acos, asin, atan, atan2, cos, sin, sin_cos, tan};
pub use vec2::{canonical_bits, clampf, dist2, len2, normalize_or_zero};

pub const PI: f32 = core::f32::consts::PI;
pub const TAU: f32 = core::f32::consts::TAU;
