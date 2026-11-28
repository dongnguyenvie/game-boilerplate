//! `RelayReader` over any bytes: every block decodes or errors, and a frame holds at most
//! `MAX_FRAME_TICKS` blocks (bounded time).
#![no_main]

use libfuzzer_sys::fuzz_target;
use rb_sim_netcode::{MAX_FRAME_TICKS, RelayReader, TickInputs};

fuzz_target!(|data: &[u8]| {
    let Ok((_, mut r)) = RelayReader::new(data) else {
        return;
    };
    let mut prev = TickInputs::default();
    let mut cur = TickInputs::default();
    let mut n = 0;
    while let Ok(true) = r.next_block(&prev, &mut cur) {
        prev = cur;
        n += 1;
        assert!(n <= MAX_FRAME_TICKS, "more blocks than a frame holds");
    }
});
