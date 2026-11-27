//! 2D helpers on plain f32 pairs. No `mul_add`: FMA availability differs between targets.

#[inline]
pub fn len2(x: f32, y: f32) -> f32 {
    x * x + y * y
}

/// Unit vector of `(x, y)`, or `(0, 0)` when the length is zero or not finite.
#[inline]
pub fn normalize_or_zero(x: f32, y: f32) -> (f32, f32) {
    let l2 = len2(x, y);
    if l2 > 0.0 && l2.is_finite() {
        let inv = 1.0 / l2.sqrt();
        (x * inv, y * inv)
    } else {
        (0.0, 0.0)
    }
}

#[inline]
pub fn dist2(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    len2(bx - ax, by - ay)
}

/// Explicit compares: `f32::clamp` panics on NaN bounds. A NaN `v` passes through.
#[inline]
pub fn clampf(v: f32, lo: f32, hi: f32) -> f32 {
    let v = if v < lo { lo } else { v };
    if v > hi { hi } else { v }
}

/// Every NaN maps to `0x7fc0_0000`, everything else to `to_bits()`. Used by every state hash.
#[inline]
pub fn canonical_bits(v: f32) -> u32 {
    if v.is_nan() { 0x7fc0_0000 } else { v.to_bits() }
}
