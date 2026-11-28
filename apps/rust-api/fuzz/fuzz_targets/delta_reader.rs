//! `DeltaReader` over any bytes, with and without baselines: records decode or error; the count
//! in the header bounds the loop.
#![no_main]

use libfuzzer_sys::fuzz_target;
use rb_sim_netcode::{DeltaReader, QEntity};

fuzz_target!(|data: &[u8]| {
    for with_base in [false, true] {
        let Ok((h, mut r)) = DeltaReader::new(data) else {
            return;
        };
        let base = |id: u16| with_base.then(|| QEntity { id, ..QEntity::default() });
        let mut n = 0u32;
        while let Ok(Some(_)) = r.next(base) {
            n += 1;
            assert!(n <= u32::from(h.count), "more records than the header counts");
        }
    }
});
