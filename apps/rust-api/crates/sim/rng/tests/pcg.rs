//! T1: `Pcg32` is the reference PCG32, and its helpers stay in range.

use rb_sim_rng::Pcg32;

/// The output of `pcg32_srandom_r(&rng, 42, 54)` in the reference C library (pcg32-demo).
#[test]
fn matches_the_pcg_reference_sequence() {
    let mut rng = Pcg32::new(42, 54);
    let got: [u32; 6] = core::array::from_fn(|_| rng.next_u32());
    assert_eq!(
        got,
        [
            0xa15c_02b7,
            0x7b47_f409,
            0xba1d_3330,
            0x83d2_f293,
            0xbfa4_784b,
            0xcbed_606e
        ]
    );
}

#[test]
fn below_stays_in_range_and_reaches_every_value() {
    let mut rng = Pcg32::new(7, 1);
    let mut seen = [false; 7];
    for _ in 0..10_000 {
        seen[rng.below(7) as usize] = true;
    }
    assert_eq!(seen, [true; 7]);
    assert_eq!(rng.below(1), 0);
    assert_eq!(rng.below(0), 0);
    for _ in 0..1_000 {
        assert!(rng.below(u32::MAX) < u32::MAX);
    }
}

#[test]
fn floats_stay_in_the_half_open_range() {
    let mut rng = Pcg32::new(9, 2);
    for _ in 0..100_000 {
        let f = rng.next_f32();
        assert!((0.0..1.0).contains(&f));
        let r = rng.range_f32(-3.0, 5.0);
        assert!((-3.0..=5.0).contains(&r));
    }
}

#[test]
fn a_restored_state_resumes_the_stream() {
    let mut rng = Pcg32::new(1234, 3);
    for _ in 0..17 {
        rng.next_u32();
    }
    let mut copy = Pcg32::from_state(rng.state());
    assert_eq!(copy, rng);
    for _ in 0..100 {
        assert_eq!(copy.next_u32(), rng.next_u32());
    }
}

#[test]
fn streams_are_independent() {
    let (mut a, mut b) = (Pcg32::new(1, 1), Pcg32::new(1, 2));
    assert!((0..16).any(|_| a.next_u32() != b.next_u32()));
}
