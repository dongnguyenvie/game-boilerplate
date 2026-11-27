//! T3: the replay golden. A seed plus scripted commands must give the committed hashes, on this
//! build and (`scripts/check-wasm-hash.mjs`, the same files) on wasm32.

mod common;

use std::path::PathBuf;

use common::{Replay, script};
use rb_sim_contract::EventKind;
use rb_sim_world::World;

/// `(file, ticks, decos, seed, a hash every N ticks)`: every tick for a small world, so a mismatch
/// names the first bad tick, and the demo's 50k world every second.
const GOLDEN: [(&str, u32, u32, u64, u32); 2] = [
    ("replay-small.txt", 600, 2_000, 0x5eed, 1),
    ("replay-50k.txt", 600, 50_000, 1, 60),
];

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn replays_match_the_committed_hashes() {
    for (name, ticks, decos, seed, every) in GOLDEN {
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            let mut replay = script(ticks, decos, seed);
            replay.hashes = (1u32..)
                .zip(replay.run())
                .filter(|(t, _)| t % every == 0)
                .collect();
            std::fs::write(fixture(name), replay.format()).unwrap();
        }
        let replay = Replay::parse(&std::fs::read_to_string(fixture(name)).unwrap());
        // A truncated or edited fixture must not pass by checking nothing.
        assert_eq!((replay.ticks, replay.deco_count), (ticks, decos), "{name}");
        assert_eq!(replay.hashes.len() as u32, ticks / every, "{name}");
        assert_eq!(replay.cmds, script(ticks, decos, seed).cmds, "{name}");

        let got = replay.run();
        for &(t, want) in &replay.hashes {
            let have = got[t as usize - 1];
            assert!(
                have == want,
                "{name}: first mismatch at tick {t}: {have:016x}, committed {want:016x}"
            );
        }
    }
}

/// A golden that never exercises a rule proves nothing about it.
#[test]
fn the_golden_replay_reaches_every_rule() {
    let replay = script(GOLDEN[0].1, GOLDEN[0].2, GOLDEN[0].3);
    let mut world = World::new(replay.config()).unwrap();
    let mut seen = [0u32; 5];
    for t in 1..=replay.ticks {
        replay.step(&mut world, t);
        for e in world.events() {
            seen[e.kind as usize] += 1;
        }
    }
    for kind in [
        EventKind::Fire,
        EventKind::Hit,
        EventKind::Kill,
        EventKind::Respawn,
    ] {
        assert!(seen[kind as usize] > 0, "no {kind:?} event: {seen:?}");
    }
    assert_eq!(world.cmds_rejected(), 3);
}
