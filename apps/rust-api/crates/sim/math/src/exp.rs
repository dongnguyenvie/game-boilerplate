//! Exponentials and logarithms through libm, plus the IEEE-exact square root.

#[inline]
pub fn exp(x: f32) -> f32 {
    libm::expf(x)
}

#[inline]
pub fn ln(x: f32) -> f32 {
    libm::logf(x)
}

#[inline]
pub fn powf(x: f32, y: f32) -> f32 {
    libm::powf(x, y)
}

#[inline]
pub fn exp2(x: f32) -> f32 {
    libm::exp2f(x)
}

#[inline]
pub fn log2(x: f32) -> f32 {
    libm::log2f(x)
}

/// `f32::sqrt` is exact in IEEE 754; re-exported so sim code has one import path.
#[inline]
pub fn sqrt(x: f32) -> f32 {
    x.sqrt()
}
