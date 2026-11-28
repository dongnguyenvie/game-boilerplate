//! `decode_control::<Hello>` (the first message a game node reads from anyone) on any bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;
use rb_sim_netcode::{Hello, decode_control};

fuzz_target!(|data: &[u8]| {
    let _ = decode_control::<Hello>(data);
});
