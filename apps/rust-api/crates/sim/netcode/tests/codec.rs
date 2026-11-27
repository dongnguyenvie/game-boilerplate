//! T1 (server.md §10): bit IO edge cases, message round trips, property tests of the relay and
//! delta codecs, and the no-alloc rule of §7 for every encode/decode path.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

use allocation_counter::measure;
use proptest::prelude::*;
use rb_sim_netcode::{
    BitReader, BitWriter, DELTA_HEADER, DecodeError, DeltaHeader, DeltaReader, DeltaWriter,
    EncodeError, EncodedBlock, Hello, INPUT_HEADER, InputFrame, Kick, KickReason, MatchEvent,
    MsgTag, NetMode, Ping, Pong, QEntity, RELAY_MAX, Record, Reject, RejectCode, RelayHeader,
    RelayReader, ResyncReason, ResyncRequest, RosterEntry, STATE_CHUNK_MAX, StateAssembler,
    StateChunk, SysCmd, TICK_BLOCK_MAX, TickInputs, Welcome, chunk_state, decode_control,
    decode_input, encode_control, encode_input, encode_tick_block, peek_tag, write_relay,
};

// ---- Bit IO -------------------------------------------------------------------------------------

#[test]
fn bits_round_trip_every_width_at_every_alignment() {
    for lead in 0..8u32 {
        for bits in 1..=32u32 {
            let mut buf = [0u8; 16];
            let max = if bits == 32 {
                u32::MAX
            } else {
                (1 << bits) - 1
            };
            let values = [0, 1, max, max / 3, max ^ 0x5555_5555 & max];
            for v in values {
                let mut w = BitWriter::new(&mut buf);
                if lead > 0 {
                    w.put(1, lead);
                }
                w.put(v, bits);
                w.put(1, 1);
                let n = w.finish().unwrap();
                assert_eq!(n, (lead + bits + 1).div_ceil(8) as usize);
                let mut r = BitReader::new(&buf[..n]);
                if lead > 0 {
                    assert_eq!(r.get(lead), 1);
                }
                assert_eq!(r.get(bits), v, "lead {lead} bits {bits}");
                assert!(r.get_bool());
                r.finish().unwrap();
            }
        }
    }
}

#[test]
fn bits_zigzag_covers_the_signed_range() {
    for bits in [2u32, 8, 12, 16, 32] {
        let half = if bits == 32 {
            i32::MAX
        } else {
            (1i32 << (bits - 1)) - 1
        };
        for v in [0, -1, 1, half, -half - 1, half / 2, -half / 2] {
            let mut buf = [0u8; 8];
            let mut w = BitWriter::new(&mut buf);
            w.put_zigzag(v, bits);
            let n = w.finish().unwrap();
            let mut r = BitReader::new(&buf[..n]);
            assert_eq!(r.get_zigzag(bits), v, "{v} in {bits} bits");
        }
    }
}

#[test]
fn bits_overflow_and_overrun_are_sticky_errors() {
    let mut buf = [0u8; 2];
    let mut w = BitWriter::new(&mut buf);
    w.put(0xFFFF, 16);
    w.put(1, 1);
    assert_eq!(w.finish(), Err(EncodeError::Overflow));

    let data = [0xAB];
    let mut r = BitReader::new(&data);
    assert_eq!(r.get(8), 0xAB);
    assert_eq!(r.get(1), 0);
    assert_eq!(r.get(8), 0);
    assert_eq!(r.finish(), Err(DecodeError::Truncated));
}

#[test]
fn bits_align_pads_and_skips_to_the_byte() {
    let mut buf = [0u8; 4];
    let mut w = BitWriter::new(&mut buf);
    w.put(0b101, 3);
    w.align();
    w.put(0x7F, 8);
    assert_eq!(w.bit_len(), 16);
    let n = w.finish().unwrap();
    assert_eq!(&buf[..n], &[0b101, 0x7F]);
    let mut r = BitReader::new(&buf[..n]);
    assert_eq!(r.get(3), 0b101);
    r.align();
    assert_eq!(r.byte_pos(), 1);
    assert_eq!(r.get(8), 0x7F);
}

// ---- Input --------------------------------------------------------------------------------------

#[test]
fn input_round_trip_sanitizes_and_validates() {
    let frames = [
        InputFrame {
            buttons: 0xFFFF,
            move_x: i16::MIN,
            move_y: 7,
            aim: 9,
        },
        InputFrame {
            buttons: 1,
            move_x: 32767,
            move_y: -32767,
            aim: u16::MAX,
        },
    ];
    let mut buf = [0u8; 80];
    let n = encode_input(&mut buf, 100, 90, &frames).unwrap();
    assert_eq!(n, INPUT_HEADER + 16);
    let p = decode_input(&buf[..n], 55).unwrap();
    assert_eq!(
        (p.newest_tick, p.ack_tick, p.count, p.recv_us),
        (100, 90, 2, 55)
    );
    assert_eq!(
        p.frames[0],
        InputFrame {
            buttons: 1,
            move_x: -32767,
            move_y: 7,
            aim: 9
        }
    );
    assert_eq!(p.frames[1], frames[1]);

    assert_eq!(
        decode_input(&buf[..n - 1], 0).unwrap_err(),
        DecodeError::BadLength
    );
    assert_eq!(
        decode_input(&buf[..5], 0).unwrap_err(),
        DecodeError::Truncated
    );
    let mut bad = buf;
    bad[0] = MsgTag::Relay as u8;
    assert_eq!(decode_input(&bad[..n], 0).unwrap_err(), DecodeError::BadTag);
    // count 2 at tick 0 would name tick -1.
    let n0 = encode_input(&mut buf, 0, 0, &frames).unwrap();
    assert_eq!(
        decode_input(&buf[..n0], 0).unwrap_err(),
        DecodeError::BadValue
    );
    let mut zero = [0u8; INPUT_HEADER];
    zero[0] = MsgTag::Input as u8;
    assert_eq!(decode_input(&zero, 0).unwrap_err(), DecodeError::BadLength);
    assert!(encode_input(&mut buf, 9, 0, &[]).is_err());
    assert!(encode_input(&mut buf, 9, 0, &[InputFrame::default(); 9]).is_err());
}

// ---- Relay --------------------------------------------------------------------------------------

fn frame(b: u16, x: i16, y: i16, a: u16) -> InputFrame {
    InputFrame {
        buttons: b,
        move_x: x,
        move_y: y,
        aim: a,
    }
}

/// Encodes `seq` (consecutive ticks, `seq[0]` is the prev of `seq[1]`) and decodes it back.
fn relay_round_trip(seq: &[TickInputs], hash: Option<(u32, u64)>) -> Vec<TickInputs> {
    let mut blocks = vec![EncodedBlock::default(); seq.len() - 1];
    for i in 1..seq.len() {
        encode_tick_block(&seq[i], &seq[i - 1], &mut blocks[i - 1]);
        assert!(usize::from(blocks[i - 1].len) <= TICK_BLOCK_MAX);
    }
    let header = RelayHeader {
        newest_tick: seq[seq.len() - 1].tick,
        count: (seq.len() - 1) as u8,
        ack_input_tick: 77,
        lead_100us: -12,
        overflow: true,
        hash,
    };
    let mut buf = vec![0u8; RELAY_MAX];
    let n = write_relay(&mut buf, &header, blocks.iter()).unwrap();
    let (h, mut r) = RelayReader::new(&buf[..n]).unwrap();
    assert_eq!(h, header);
    let mut out = Vec::new();
    let mut prev = seq[0];
    let mut cur = TickInputs::default();
    while r.next_block(&prev, &mut cur).unwrap() {
        out.push(cur);
        prev = cur;
    }
    out
}

#[test]
fn relay_round_trip_with_system_commands_and_hash() {
    let mut a = TickInputs {
        tick: 10,
        active: 0b11,
        ..TickInputs::default()
    };
    a.inputs[0] = frame(1, 5, -5, 3);
    let mut b = TickInputs {
        tick: 11,
        active: 0b111,
        ..a
    };
    b.sys_len = 0;
    b.push_sys(SysCmd::Join {
        slot: 2,
        bot: false,
    });
    b.inputs[2] = frame(0, 1, 1, 1);
    let mut c = TickInputs {
        tick: 12,
        active: 0b101,
        ..TickInputs::default()
    };
    c.push_sys(SysCmd::Leave { slot: 1 });
    c.push_sys(SysCmd::Join { slot: 7, bot: true });
    c.inputs[0] = a.inputs[0];
    c.inputs[2] = frame(1, -32767, 32767, 65535);
    let got = relay_round_trip(&[a, b, c], Some((12, 0xDEAD_BEEF_0102_0304)));
    assert_eq!(got, vec![b, c]);
    let got = relay_round_trip(&[a, b], None);
    assert_eq!(got, vec![b]);
}

#[test]
fn relay_reader_rejects_bad_headers() {
    let mut buf = [0u8; 32];
    buf[0] = MsgTag::Relay as u8;
    assert_eq!(
        RelayReader::new(&buf[..12]).err(),
        Some(DecodeError::Truncated)
    );
    // count 0.
    assert_eq!(
        RelayReader::new(&buf[..13]).err(),
        Some(DecodeError::BadValue)
    );
    buf[5] = 17;
    buf[1] = 100;
    assert_eq!(
        RelayReader::new(&buf[..13]).err(),
        Some(DecodeError::BadValue)
    );
    buf[5] = 1;
    buf[12] = 0x80;
    assert_eq!(
        RelayReader::new(&buf[..13]).err(),
        Some(DecodeError::BadValue)
    );
    buf[12] = 1; // hash flag without the hash bytes
    assert_eq!(
        RelayReader::new(&buf[..20]).err(),
        Some(DecodeError::Truncated)
    );
    let big = vec![MsgTag::Relay as u8; RELAY_MAX + 1];
    assert_eq!(RelayReader::new(&big).err(), Some(DecodeError::BadLength));
    // A truncated block.
    buf[12] = 0;
    buf[13] = 0xFF; // all 8 slots active, nothing follows
    let (_, mut r) = RelayReader::new(&buf[..14]).unwrap();
    let mut out = TickInputs::default();
    assert_eq!(
        r.next_block(&TickInputs::default(), &mut out),
        Err(DecodeError::Truncated)
    );
}

#[test]
fn write_relay_checks_count_and_space() {
    let blocks = [EncodedBlock::default(); 2];
    let h = RelayHeader {
        newest_tick: 5,
        count: 3,
        ..RelayHeader::default()
    };
    let mut buf = [0u8; RELAY_MAX];
    assert_eq!(
        write_relay(&mut buf, &h, blocks.iter()),
        Err(EncodeError::Overflow)
    );
    let mut small = [0u8; 10];
    assert_eq!(
        write_relay(&mut small, &h, blocks.iter()),
        Err(EncodeError::Overflow)
    );
}

fn arb_frame() -> impl Strategy<Value = InputFrame> {
    // Few distinct values, so repeats (the 1-bit "same" form) are common.
    (0u16..2, -2i16..2, -2i16..2, 0u16..3).prop_map(|(b, x, y, a)| frame(b, x * 16000, y, a))
}

fn arb_ticks() -> impl Strategy<Value = Vec<TickInputs>> {
    let tick = (
        any::<u8>(),
        prop::collection::vec(arb_frame(), 8),
        prop::collection::vec((0u8..2, 0u8..8, any::<bool>()), 0..=3),
    );
    (1u32..1_000_000, prop::collection::vec(tick, 2..=17)).prop_map(|(start, ticks)| {
        ticks
            .into_iter()
            .enumerate()
            .map(|(i, (active, inputs, sys))| {
                let mut t = TickInputs {
                    tick: start + i as u32,
                    active,
                    ..TickInputs::default()
                };
                for (s, f) in inputs.into_iter().enumerate() {
                    if t.has(s) {
                        t.inputs[s] = f;
                    }
                }
                for (kind, slot, bot) in sys {
                    t.push_sys(if kind == 0 {
                        SysCmd::Join { slot, bot }
                    } else {
                        SysCmd::Leave { slot }
                    });
                }
                t
            })
            .collect()
    })
}

proptest! {
    #[test]
    fn relay_round_trips_random_tick_sequences(seq in arb_ticks(), hash in any::<Option<(u32, u64)>>()) {
        let got = relay_round_trip(&seq, hash);
        prop_assert_eq!(&got[..], &seq[1..]);
    }

    #[test]
    fn relay_reader_never_panics_on_random_bytes(mut bytes in prop::collection::vec(any::<u8>(), 0..400)) {
        if let Some(b) = bytes.first_mut() { *b = MsgTag::Relay as u8; }
        if let Ok((_, mut r)) = RelayReader::new(&bytes) {
            let mut prev = TickInputs::default();
            let mut cur = TickInputs::default();
            while let Ok(true) = r.next_block(&prev, &mut cur) { prev = cur; }
        }
    }

    #[test]
    fn decode_input_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..100)) {
        let _ = decode_input(&bytes, 0);
    }

    #[test]
    fn deltas_round_trip_random_entities(pairs in prop::collection::vec((arb_entity(), arb_entity(), any::<u8>()), 1..40)) {
        delta_round_trip(&pairs);
    }

    #[test]
    fn delta_reader_never_panics(mut bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        if let Some(b) = bytes.first_mut() { *b = MsgTag::StateDelta as u8; }
        if let Ok((_, mut r)) = DeltaReader::new(&bytes) {
            let base = QEntity::default();
            while let Ok(Some(_)) = r.next(|_| Some(base)) {}
        }
    }

    #[test]
    fn decode_control_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let _ = decode_control::<Hello<'_>>(&bytes);
        let _ = decode_control::<Welcome>(&bytes);
        let _ = decode_control::<StateChunk<'_>>(&bytes);
        let _ = decode_control::<MatchEvent>(&bytes);
    }
}

// ---- Delta --------------------------------------------------------------------------------------

fn arb_entity() -> impl Strategy<Value = QEntity> {
    (
        0u16..4096,
        0u8..3,
        0u8..3,
        0u32..(1 << 18),
        0u32..(1 << 18),
        -2048i16..2048,
        -2048i16..2048,
        0u16..1024,
        any::<u8>(),
        any::<u8>(),
    )
        .prop_map(
            |(id, generation, kind, x, y, vx, vy, rot, hp, flags)| QEntity {
                id,
                generation,
                kind,
                x,
                y,
                vx,
                vy,
                rot,
                hp,
                flags,
            },
        )
}

/// `pairs`: (current, base, mode): mode 0..64 no base, 64..128 a nearby move, else the base given.
fn delta_round_trip(pairs: &[(QEntity, QEntity, u8)]) {
    let mut records = Vec::new();
    for (i, (cur, base, mode)) in pairs.iter().enumerate() {
        let mut cur = *cur;
        cur.id = i as u16;
        let base = match mode {
            0..64 => None,
            64..128 => {
                let mut b = cur;
                b.x = b.x.saturating_sub(u32::from(*mode) - 64);
                b.y = (b.y + 3).min((1 << 18) - 1);
                Some(b)
            }
            _ => Some(QEntity {
                id: cur.id,
                ..*base
            }),
        };
        records.push((cur, base));
    }
    let header = DeltaHeader {
        tick: 9,
        ack_input_tick: 8,
        lead_100us: -3,
        own_id: 1,
        count: 0,
    };
    let mut buf = vec![0u8; 4096];
    let mut w = DeltaWriter::new(&mut buf, &header, 4096);
    let mut bits = 0;
    for (cur, base) in &records {
        bits += DeltaWriter::cost_bits(cur, base.as_ref());
        assert!(w.entity(cur, base.as_ref()));
    }
    assert!(w.remove(4095));
    let n = w.finish().unwrap();
    assert_eq!(n, DELTA_HEADER + (bits as usize + 14).div_ceil(8));
    let (h, mut r) = DeltaReader::new(&buf[..n]).unwrap();
    assert_eq!(
        h,
        DeltaHeader {
            count: records.len() as u16 + 1,
            ..header
        }
    );
    for (cur, base) in &records {
        let got = r.next(|id| base.filter(|b| b.id == id)).unwrap();
        assert_eq!(got, Some(Record::Upsert(*cur)));
    }
    assert_eq!(r.next(|_| None).unwrap(), Some(Record::Remove(4095)));
    assert_eq!(r.next(|_| None).unwrap(), None);
}

#[test]
fn delta_respects_the_budget_and_needs_a_baseline() {
    let e = QEntity {
        id: 3,
        x: 100,
        y: 100,
        ..QEntity::default()
    };
    let header = DeltaHeader::default();
    let mut buf = [0u8; 64];
    // Header 15 bytes, body 17 bytes = 136 bits: one FULL record (116 bits) and a removal (14).
    let mut w = DeltaWriter::new(&mut buf, &header, 32);
    assert_eq!(DeltaWriter::cost_bits(&e, None), 116);
    assert!(w.entity(&e, None));
    assert!(!w.entity(&e, None));
    assert!(w.remove(4));
    assert!(!w.remove(5));
    let n = w.finish().unwrap();
    assert!(n <= 32);

    let mut base = e;
    base.x = 90;
    let mut w = DeltaWriter::new(&mut buf, &header, 64);
    assert!(w.entity(&e, Some(&base)));
    let n = w.finish().unwrap();
    let (_, mut r) = DeltaReader::new(&buf[..n]).unwrap();
    assert_eq!(r.next(|_| None), Err(DecodeError::MissingBaseline));

    let mut tiny = [0u8; 8];
    let w = DeltaWriter::new(&mut tiny, &header, 64);
    assert_eq!(w.finish(), Err(EncodeError::Overflow));
}

#[test]
fn delta_rejects_a_small_move_out_of_the_field() {
    let base = QEntity {
        id: 1,
        x: 0,
        y: 0,
        ..QEntity::default()
    };
    let cur = QEntity { x: 5, ..base };
    let mut buf = [0u8; 64];
    let mut w = DeltaWriter::new(&mut buf, &DeltaHeader::default(), 64);
    assert!(w.entity(&cur, Some(&base)));
    let n = w.finish().unwrap();
    let (_, mut r) = DeltaReader::new(&buf[..n]).unwrap();
    // The receiver's base is further right: x = 5 - ... stays in range; a base at 2^18-1 overflows.
    let far = QEntity {
        x: (1 << 18) - 1,
        ..base
    };
    assert_eq!(r.next(|_| Some(far)), Err(DecodeError::BadValue));
}

// ---- Control messages and state transfer --------------------------------------------------------

fn round_trip<T>(msg: &T)
where
    T: rb_sim_netcode::Control
        + serde::Serialize
        + for<'a> serde::Deserialize<'a>
        + PartialEq
        + std::fmt::Debug,
{
    let mut buf = [0u8; 1024];
    let n = encode_control(msg, &mut buf).unwrap();
    assert!(n <= T::TAG.max_size(), "{:?} {n} bytes", T::TAG);
    assert_eq!(peek_tag(&buf[..n]).unwrap(), T::TAG);
    assert_eq!(&decode_control::<T>(&buf[..n]).unwrap(), msg);
}

pub fn full_welcome() -> Welcome {
    let mut roster = [RosterEntry::default(); 8];
    for (i, r) in roster.iter_mut().enumerate() {
        *r = RosterEntry {
            slot: i as u8,
            user_id: [0xEE; 16],
            connected: i % 2 == 0,
        };
    }
    Welcome {
        proto: u16::MAX,
        session: u64::MAX,
        slot: 7,
        mode: NetMode::StateSync,
        tick_hz: 60,
        server_tick: u32::MAX,
        state_tick: u32::MAX,
        state_len: u32::MAX,
        seed: u64::MAX,
        world_cfg: 3,
        input_redundancy: 2,
        max_predict: 16,
        hash_every: 30,
        roster_len: 8,
        roster,
    }
}

#[test]
fn control_messages_round_trip_within_their_max_size() {
    round_trip(&full_welcome());
    for code in RejectCode::ALL {
        round_trip(&Reject {
            code,
            retry_after_ms: u32::MAX,
        });
    }
    round_trip(&Ping {
        client_us: u32::MAX,
    });
    round_trip(&Pong {
        client_us: u32::MAX,
        server_tick_q8: u32::MAX,
    });
    round_trip(&rb_sim_netcode::Leave {});
    for reason in [
        KickReason::SlowConsumer,
        KickReason::Replaced,
        KickReason::Idle,
        KickReason::Protocol,
        KickReason::RateLimited,
        KickReason::MatchEnded,
        KickReason::RoomFailed,
        KickReason::ServerShutdown,
    ] {
        round_trip(&Kick { reason });
    }
    for reason in [
        ResyncReason::Desync,
        ResyncReason::Gap,
        ResyncReason::Decode,
    ] {
        round_trip(&ResyncRequest {
            reason,
            tick: u32::MAX,
            client_hash: u64::MAX,
        });
    }
    round_trip(&MatchEvent::PlayerConnected { slot: 7 });
    round_trip(&MatchEvent::PlayerDisconnected { slot: 7 });
    round_trip(&MatchEvent::Ended {
        tick: u32::MAX,
        winner: Some(7),
        scores: [u32::MAX; 8],
    });

    let ticket = [7u8; 300];
    let hello = Hello {
        proto: 1,
        fingerprint: u64::MAX,
        ticket: &ticket,
        resume_tick: Some(u32::MAX),
        build: u32::MAX,
    };
    let mut buf = [0u8; 1024];
    let n = encode_control(&hello, &mut buf).unwrap();
    assert_eq!(decode_control::<Hello<'_>>(&buf[..n]).unwrap(), hello);
}

#[test]
fn decode_control_checks_tag_and_size() {
    let mut buf = [0u8; 64];
    let n = encode_control(&Ping { client_us: 1 }, &mut buf).unwrap();
    assert_eq!(
        decode_control::<Pong>(&buf[..n]).err(),
        Some(DecodeError::BadTag)
    );
    assert_eq!(
        decode_control::<Ping>(&[]).err(),
        Some(DecodeError::Truncated)
    );
    assert_eq!(
        decode_control::<Ping>(&buf[..1]).err(),
        Some(DecodeError::Postcard)
    );
    let big = [MsgTag::Ping as u8; 17];
    assert_eq!(
        decode_control::<Ping>(&big).err(),
        Some(DecodeError::BadLength)
    );
    assert_eq!(peek_tag(&[0x77]).err(), Some(DecodeError::BadTag));
    let mut small = [0u8; 2];
    assert!(encode_control(&full_welcome(), &mut small).is_err());
}

#[test]
fn state_chunks_reassemble_and_reject_out_of_order() {
    let state: Vec<u8> = (0..(STATE_CHUNK_MAX * 2 + 100)).map(|i| i as u8).collect();
    let mut asm = StateAssembler::new();
    let mut done = None;
    let mut buf = vec![0u8; STATE_CHUNK_MAX + 32];
    for (offset, bytes) in chunk_state(&state) {
        let c = StateChunk {
            state_tick: 5,
            total_len: state.len() as u32,
            offset,
            bytes,
        };
        let n = encode_control(&c, &mut buf).unwrap();
        assert!(n <= MsgTag::StateChunk.max_size());
        let c: StateChunk<'_> = decode_control(&buf[..n]).unwrap();
        if let Some(s) = asm.push(&c).unwrap() {
            done = Some(s.to_vec());
        }
    }
    assert_eq!(done.as_deref(), Some(&state[..]));
    assert_eq!(asm.state_tick(), 5);

    let c = |offset, state_tick| StateChunk {
        state_tick,
        total_len: 20,
        offset,
        bytes: &[1u8; 10],
    };
    let mut asm = StateAssembler::new();
    assert_eq!(asm.push(&c(10, 1)).err(), Some(DecodeError::BadValue)); // no begin
    assert_eq!(asm.push(&c(0, 1)).unwrap(), None);
    assert_eq!(asm.push(&c(10, 2)).err(), Some(DecodeError::BadValue)); // other tick
    assert_eq!(asm.push(&c(0, 1)).unwrap(), None); // offset 0 restarts
    assert!(asm.push(&c(10, 1)).unwrap().is_some());
    let zero = StateChunk {
        state_tick: 1,
        total_len: 0,
        offset: 0,
        bytes: &[],
    };
    assert_eq!(asm.push(&zero).err(), Some(DecodeError::BadLength));
    let over = StateChunk {
        state_tick: 1,
        total_len: 5,
        offset: 0,
        bytes: &[0; 10],
    };
    assert_eq!(asm.push(&over).err(), Some(DecodeError::BadValue));
}

// ---- §7: encode/decode never allocate -----------------------------------------------------------

#[test]
fn encode_and_decode_do_not_allocate() {
    assert!(measure(|| drop(std::hint::black_box(vec![1u8]))).count_total > 0);
    let mut a = TickInputs {
        tick: 10,
        active: 0xFF,
        ..TickInputs::default()
    };
    for (i, f) in a.inputs.iter_mut().enumerate() {
        *f = frame(1, i as i16, 2, 3);
    }
    let mut b = TickInputs { tick: 11, ..a };
    b.inputs[3] = frame(0, 9, 9, 9);
    let mut relay = [0u8; RELAY_MAX];
    let mut input = [0u8; 80];
    let mut delta = [0u8; 4096];
    let mut ctrl = [0u8; 1024];
    let e = QEntity {
        id: 5,
        x: 1000,
        y: 1000,
        ..QEntity::default()
    };
    let moved = QEntity { x: 1010, ..e };
    let info = measure(|| {
        for _ in 0..100 {
            let mut block = EncodedBlock::default();
            encode_tick_block(&b, &a, &mut block);
            let h = RelayHeader {
                newest_tick: 11,
                count: 1,
                hash: Some((11, 1)),
                ..RelayHeader::default()
            };
            let n = write_relay(&mut relay, &h, core::iter::once(&block)).unwrap();
            let (_, mut r) = RelayReader::new(&relay[..n]).unwrap();
            let mut out = TickInputs::default();
            assert!(r.next_block(&a, &mut out).unwrap());

            let n = encode_input(&mut input, 11, 10, &[b.inputs[0], b.inputs[1]]).unwrap();
            let _ = decode_input(&input[..n], 0).unwrap();

            let mut w = DeltaWriter::new(&mut delta, &DeltaHeader::default(), 600);
            w.entity(&moved, Some(&e));
            w.entity(&e, None);
            let n = w.finish().unwrap();
            let (_, mut r) = DeltaReader::new(&delta[..n]).unwrap();
            while let Some(_rec) = r.next(|_| Some(e)).unwrap() {}

            let n = encode_control(&full_welcome(), &mut ctrl).unwrap();
            let _ = decode_control::<Welcome>(&ctrl[..n]).unwrap();
            let n = encode_control(
                &Pong {
                    client_us: 1,
                    server_tick_q8: 2,
                },
                &mut ctrl,
            )
            .unwrap();
            let _ = decode_control::<Pong>(&ctrl[..n]).unwrap();
        }
    });
    assert_eq!(info.count_total, 0, "{info:?}");
}
