//! `decode_input` on any bytes: an error or a packet, never a panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(p) = rb_sim_netcode::decode_input(data, 1_000) {
        let _ = rb_sim_netcode::sanitize(p.frames[0]);
    }
});
