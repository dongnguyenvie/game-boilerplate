//! T1: the libm wrappers give fixed bits on every target, and the angle helpers hold their edges.

use rb_sim_math::*;

#[test]
fn libm_calls_are_bit_exact() {
    let (s, c) = sin_cos(2.5);
    let cases = [
        ("sin(1)", sin(1.0), 0x3f57_6aa4),
        ("cos(1)", cos(1.0), 0x3f0a_5140),
        ("sin(1e5)", sin(100_000.0), 0x3d12_6d55),
        ("sin_cos(2.5).0", s, 0x3f19_3578),
        ("sin_cos(2.5).1", c, 0xbf4d_17bf),
        ("tan(1)", tan(1.0), 0x3fc7_5923),
        ("atan2(1, 2)", atan2(1.0, 2.0), 0x3eed_6338),
        ("atan2(-3, -4)", atan2(-3.0, -4.0), 0xc01f_e0bc),
        ("asin(0.5)", asin(0.5), 0x3f06_0a92),
        ("acos(0.5)", acos(0.5), 0x3f86_0a92),
        ("atan(2)", atan(2.0), 0x3f8d_b70d),
        ("exp(1.5)", exp(1.5), 0x408f_69ff),
        ("ln(10)", ln(10.0), 0x4013_5d8e),
        ("powf(2.5, 3.5)", powf(2.5, 3.5), 0x41c5_a471),
        ("exp2(0.5)", exp2(0.5), 0x3fb5_04f3),
        ("log2(10)", log2(10.0), 0x4054_9a78),
        ("sqrt(2)", sqrt(2.0), 0x3fb5_04f3),
    ];
    for (name, got, want) in cases {
        assert_eq!(got.to_bits(), want, "{name} = {got}");
    }
}

#[test]
fn wrap_angle_edges() {
    assert_eq!(wrap_angle(PI), PI);
    assert_eq!(wrap_angle(-PI), PI, "the range is (-PI, PI]");
    assert_eq!(wrap_angle(0.0), 0.0);
    assert_eq!(wrap_angle(1.25), 1.25, "in range comes back unchanged");
    assert_eq!(wrap_angle(TAU), 0.0);
    // Just past each end, and far out of range.
    for a in [
        PI.next_up(),
        (-PI).next_down(),
        3.0 * PI,
        -3.0 * PI,
        1.0e6,
        -1.0e6,
    ] {
        let w = wrap_angle(a);
        assert!(w > -PI && w <= PI, "wrap_angle({a}) = {w}");
    }
    assert!(wrap_angle(f32::NAN).is_nan());
}

#[test]
fn angle_diff_takes_the_short_way() {
    assert!((angle_diff(3.0, -3.0) - (TAU - 6.0)).abs() < 1.0e-6);
    assert!((angle_diff(-3.0, 3.0) + (TAU - 6.0)).abs() < 1.0e-6);
    assert_eq!(angle_diff(0.0, PI), PI);
    assert_eq!(angle_diff(PI, 0.0), PI, "half a turn is +PI both ways");
    assert_eq!(angle_diff(1.0, 1.0), 0.0);
}

#[test]
fn u16_angles_round_trip() {
    assert_eq!(angle_to_u16(0.0), 0);
    assert_eq!(angle_to_u16(f32::NAN), 0);
    assert_eq!(angle_to_u16(PI), 32_768);
    assert_eq!(angle_to_u16(-PI / 2.0), 49_152);
    for q in 0..=u16::MAX {
        // Truncation may lose one step, never more, and wraps at the top.
        let back = angle_to_u16(angle_from_u16(q));
        assert!(q.wrapping_sub(back) <= 1, "{q} -> {back}");
    }
}

#[test]
fn vector_helpers_handle_degenerate_input() {
    assert_eq!(normalize_or_zero(0.0, 0.0), (0.0, 0.0));
    assert_eq!(normalize_or_zero(f32::NAN, 1.0), (0.0, 0.0));
    assert_eq!(normalize_or_zero(f32::INFINITY, 1.0), (0.0, 0.0));
    assert_eq!(normalize_or_zero(3.0, 4.0), (0.6, 0.8));
    assert_eq!(dist2(1.0, 2.0, 4.0, 6.0), 25.0);
    assert_eq!(clampf(5.0, -1.0, 1.0), 1.0);
    assert!(clampf(f32::NAN, -1.0, 1.0).is_nan());
    assert_eq!(canonical_bits(f32::from_bits(0xffc0_0001)), 0x7fc0_0000);
    assert_eq!(canonical_bits(-0.0), 0x8000_0000);
}
