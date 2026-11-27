//! T1 golden wire vectors (server.md §10): one committed `tests/golden/<name>.bin` per message
//! form, and `tests/golden/FINGERPRINT` holding the `WIRE_FINGERPRINT` they were made with. A
//! change of the wire bytes fails here until `WIRE_FINGERPRINT` is bumped and the files are
//! remade with `UPDATE_GOLDEN=1 cargo test -p rb_sim_netcode --test golden`. T2 seeds its fuzz
//! corpus from these files.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

use std::path::PathBuf;

use rb_sim_netcode::{
    DeltaHeader, DeltaWriter, EncodedBlock, Hello, InputFrame, Kick, KickReason, MatchEvent,
    NetMode, Ping, Pong, QEntity, RELAY_MAX, RelayHeader, ResyncReason, ResyncRequest, RosterEntry,
    StateChunk, SysCmd, TickInputs, WIRE_FINGERPRINT, Welcome, encode_control, encode_input,
    encode_tick_block, write_relay,
};

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let mut v = Vec::new();
    let mut buf = vec![0u8; 4096];

    let frames = [
        InputFrame {
            buttons: 0b101,
            move_x: 12000,
            move_y: -32767,
            aim: 4096,
        },
        InputFrame {
            buttons: 0,
            move_x: 0,
            move_y: 0,
            aim: 0,
        },
    ];
    let n = encode_input(&mut buf, 1000, 990, &frames).unwrap();
    v.push(("input", buf[..n].to_vec()));

    let mut a = TickInputs {
        tick: 41,
        active: 0b0000_0011,
        ..TickInputs::default()
    };
    a.inputs[0] = frames[0];
    a.inputs[1] = frames[1];
    let mut b = TickInputs {
        tick: 42,
        active: 0b0000_0111,
        ..a
    };
    b.push_sys(SysCmd::Join { slot: 2, bot: true });
    b.inputs[2] = InputFrame {
        buttons: 1,
        move_x: -1,
        move_y: 1,
        aim: 7,
    };
    let mut c = TickInputs {
        tick: 43,
        active: 0b0000_0101,
        ..b
    };
    c.sys_len = 0;
    c.push_sys(SysCmd::Leave { slot: 1 });
    c.inputs[0].aim = 4097;
    let mut blocks = [EncodedBlock::default(); 2];
    encode_tick_block(&b, &a, &mut blocks[0]);
    encode_tick_block(&c, &b, &mut blocks[1]);
    let mut relay = vec![0u8; RELAY_MAX];
    let h = RelayHeader {
        newest_tick: 43,
        count: 2,
        ack_input_tick: 40,
        lead_100us: -25,
        overflow: false,
        hash: None,
    };
    let n = write_relay(&mut relay, &h, blocks.iter()).unwrap();
    v.push(("relay", relay[..n].to_vec()));
    let h = RelayHeader {
        hash: Some((30, 0x0123_4567_89AB_CDEF)),
        overflow: true,
        ..h
    };
    let n = write_relay(&mut relay, &h, blocks.iter()).unwrap();
    v.push(("relay_hash", relay[..n].to_vec()));

    let e = QEntity {
        id: 3,
        generation: 1,
        kind: 0,
        x: 70000,
        y: 120000,
        vx: -40,
        vy: 300,
        rot: 511,
        hp: 100,
        flags: 2,
    };
    let moved = QEntity {
        x: 70012,
        vx: -38,
        ..e
    };
    let header = DeltaHeader {
        tick: 600,
        ack_input_tick: 598,
        lead_100us: 12,
        own_id: 3,
        count: 0,
    };
    let mut w = DeltaWriter::new(&mut buf, &header, 600);
    assert!(w.entity(&moved, Some(&e)));
    assert!(w.entity(&QEntity { id: 9, ..e }, None));
    assert!(w.remove(17));
    let n = w.finish().unwrap();
    v.push(("state_delta", buf[..n].to_vec()));

    let ticket = [0x5Au8; 96];
    let mut ctl = |name: &'static str, n: usize, buf: &[u8]| v.push((name, buf[..n].to_vec()));
    let n = encode_control(
        &Hello {
            proto: 1,
            fingerprint: WIRE_FINGERPRINT,
            ticket: &ticket,
            resume_tick: Some(1234),
            build: 7,
        },
        &mut buf,
    )
    .unwrap();
    ctl("hello", n, &buf);
    let mut roster = [RosterEntry::default(); 8];
    roster[0] = RosterEntry {
        slot: 0,
        user_id: [1; 16],
        connected: true,
    };
    roster[1] = RosterEntry {
        slot: 1,
        user_id: [2; 16],
        connected: false,
    };
    let welcome = Welcome {
        proto: 1,
        session: 0xABCD,
        slot: 1,
        mode: NetMode::Relay,
        tick_hz: 60,
        server_tick: 5000,
        state_tick: 4990,
        state_len: 20000,
        seed: 99,
        world_cfg: 1,
        input_redundancy: 2,
        max_predict: 16,
        hash_every: 30,
        roster_len: 2,
        roster,
    };
    let n = encode_control(&welcome, &mut buf).unwrap();
    ctl("welcome", n, &buf);
    let n = encode_control(&Ping { client_us: 123_456 }, &mut buf).unwrap();
    ctl("ping", n, &buf);
    let n = encode_control(
        &Pong {
            client_us: 123_456,
            server_tick_q8: 5000 << 8 | 77,
        },
        &mut buf,
    )
    .unwrap();
    ctl("pong", n, &buf);
    let n = encode_control(
        &Kick {
            reason: KickReason::SlowConsumer,
        },
        &mut buf,
    )
    .unwrap();
    ctl("kick", n, &buf);
    let n = encode_control(
        &ResyncRequest {
            reason: ResyncReason::Desync,
            tick: 900,
            client_hash: 0xFEED,
        },
        &mut buf,
    )
    .unwrap();
    ctl("resync_request", n, &buf);
    let bytes: Vec<u8> = (0..64u8).collect();
    let n = encode_control(
        &StateChunk {
            state_tick: 4990,
            total_len: 20000,
            offset: 8192,
            bytes: &bytes,
        },
        &mut buf,
    )
    .unwrap();
    ctl("state_chunk", n, &buf);
    let n = encode_control(
        &MatchEvent::Ended {
            tick: 10800,
            winner: Some(1),
            scores: [3, 5, 0, 0, 0, 0, 0, 0],
        },
        &mut buf,
    )
    .unwrap();
    ctl("match_ended", n, &buf);
    v
}

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

#[test]
fn wire_bytes_match_the_golden_vectors() {
    let fp_file = dir().join("FINGERPRINT");
    let fp = format!("{WIRE_FINGERPRINT:#018x}\n");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(dir()).unwrap();
        for (name, bytes) in vectors() {
            std::fs::write(dir().join(format!("{name}.bin")), bytes).unwrap();
        }
        std::fs::write(&fp_file, &fp).unwrap();
        return;
    }
    let recorded =
        std::fs::read_to_string(&fp_file).expect("tests/golden/FINGERPRINT (UPDATE_GOLDEN=1)");
    let mut changed = Vec::new();
    for (name, bytes) in vectors() {
        let path = dir().join(format!("{name}.bin"));
        let golden = std::fs::read(&path).unwrap_or_else(|_| panic!("missing {}", path.display()));
        if golden != bytes {
            changed.push(name);
        }
    }
    if recorded == fp {
        assert!(
            changed.is_empty(),
            "wire bytes of {changed:?} changed but WIRE_FINGERPRINT did not: bump it (and NET_PROTO_VERSION \
             if old clients break), then UPDATE_GOLDEN=1"
        );
    } else {
        panic!(
            "WIRE_FINGERPRINT is {fp} but the goldens were made with {recorded}: remake them with UPDATE_GOLDEN=1"
        );
    }
}
