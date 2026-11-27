//! docs/specs/client.md §3.2: under 2 ns per draw. 1000 dependent draws per iteration, so the
//! reported time in µs is the cost of one draw in ns.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use rb_sim_rng::Pcg32;

fn benches(c: &mut Criterion) {
    let mut rng = Pcg32::new(1, 1);
    c.bench_function("rng_next_u32_x1000", |b| {
        b.iter(|| {
            let mut acc = 0u32;
            for _ in 0..1_000 {
                acc ^= rng.next_u32();
            }
            black_box(acc)
        })
    });
}

criterion_group!(group, benches);
criterion_main!(group);
