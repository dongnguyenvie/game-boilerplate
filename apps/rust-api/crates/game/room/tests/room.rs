//! T3 (server.md §10): jitter buffer, lifecycle, outbox rules, hashes, the match end, and the
//! two room fixes of PR #12 (the jitter ring collision at `last + 1 + 64`, `inputs_late`
//! counted once per packet).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

mod common;

use bytes::Bytes;
use common::{ARENA8, SHORT, SHORT_SYNC, Sim, replay};
use rb_game_room::{InputBuffer, RoomDefaults, RoomEffect, RoomStatus};
use rb_sim_netcode::{
    Inbound, InputFrame, InputPacket, Kick, KickReason, MAX_REDUNDANCY, MsgTag, StateChunk,
    TickInputs, Welcome, decode_control, peek_tag,
};

fn f(move_x: i16) -> InputFrame {
    InputFrame {
        buttons: 1,
        move_x,
        move_y: 0,
        aim: 0,
    }
}

/// Pushes one `Input` packet (frames newest first) into peer `i`'s ring.
fn push(sim: &mut Sim, i: usize, newest_tick: u32, frames: &[InputFrame]) {
    let mut fr = [InputFrame::default(); MAX_REDUNDANCY];
    fr[..frames.len()].copy_from_slice(frames);
    let pk = InputPacket {
        newest_tick,
        ack_tick: 0,
        count: frames.len() as u8,
        frames: fr,
        recv_us: sim.now,
    };
    assert!(
        sim.peers[i]
            .tx
            .as_mut()
            .unwrap()
            .push(Inbound::Input(pk))
            .is_ok()
    );
}

fn steps(sim: &mut Sim, n: u32) {
    for _ in 0..n {
        sim.step_room();
    }
}

fn applied(sim: &Sim, i: usize) -> Vec<TickInputs> {
    let log: Vec<Bytes> = sim.peers[i]
        .outbox
        .0
        .lock()
        .unwrap()
        .q
        .iter()
        .cloned()
        .collect();
    replay(&log).ticks
}

fn input_at(ticks: &[TickInputs], tick: u32, slot: usize) -> InputFrame {
    ticks
        .iter()
        .find(|t| t.tick == tick)
        .unwrap_or_else(|| panic!("tick {tick} not relayed"))
        .inputs[slot]
}

fn tags(frames: &[Bytes]) -> Vec<MsgTag> {
    frames.iter().map(|m| peek_tag(m).unwrap()).collect()
}

/// A room with one raw peer in slot 0, stepped to `tick`.
fn raw_room(defaults: RoomDefaults, tick: u32) -> Sim {
    let mut sim = Sim::new(&ARENA8, defaults, 11);
    sim.raw(0);
    steps(&mut sim, tick);
    sim
}

#[test]
fn input_buffer_keeps_the_first_copy_and_tags_by_tick() {
    let mut b = InputBuffer::default();
    b.put(5, f(1));
    b.put(5, f(2)); // a later duplicate is ignored
    b.put(69, f(3)); // same index as 5, newer tick: replaces it
    assert_eq!(b.newest, 69);
    assert_eq!(b.take(5), None);
    assert_eq!(b.take(69), Some(f(3)));
    assert_eq!(b.take(69), None);
    b.put(7, f(4));
    b.clear();
    assert_eq!((b.take(7), b.newest), (None, 0));
}

/// PR #12: an input for `last + 1 + 64` shares the ring index of `last + 1`; it must be counted
/// early and dropped, not replace the input the next tick needs.
#[test]
fn input_64_ticks_ahead_is_early_and_keeps_the_next_tick() {
    let mut sim = raw_room(RoomDefaults::default(), 10);
    let last = sim.room.tick();
    push(&mut sim, 0, last + 1, &[f(100)]);
    push(&mut sim, 0, last + 1 + 64, &[f(-200)]);
    push(&mut sim, 0, last + 64, &[f(300)]); // the farthest input the ring holds
    let (s, _) = sim.step_room();
    assert_eq!((s.inputs_early, s.inputs_late), (1, 0));
    steps(&mut sim, 64);
    let ticks = applied(&sim, 0);
    assert_eq!(input_at(&ticks, last + 1, 0), f(100));
    assert_eq!(input_at(&ticks, last + 64, 0), f(300));
    // `last + 65` repeats `last + 64`: the early input was dropped, never applied.
    assert_eq!(input_at(&ticks, last + 65, 0), f(300));
    assert!(ticks.iter().all(|t| t.inputs[0] != f(-200)));
}

/// PR #12: redundant older copies in a packet are expected; only a late newest frame counts.
#[test]
fn redundant_copies_are_not_counted_late() {
    let mut sim = raw_room(RoomDefaults::default(), 10);
    let last = sim.room.tick();
    push(&mut sim, 0, last + 1, &[f(1), f(2), f(3), f(4)]);
    let (s, _) = sim.step_room();
    assert_eq!(s.inputs_late, 0);
    // A whole packet behind the room: one late input, whatever its redundancy.
    push(&mut sim, 0, last + 1, &[f(1), f(2), f(3), f(4)]);
    push(&mut sim, 0, last, &[f(2), f(3)]);
    let (s, _) = sim.step_room();
    assert_eq!(s.inputs_late, 2);
    assert_eq!(s.inputs_missing, 1);
}

#[test]
fn missing_input_repeats_the_last_then_goes_neutral() {
    let mut sim = raw_room(RoomDefaults::default(), 10);
    let last = sim.room.tick();
    push(&mut sim, 0, last + 1, &[f(500)]);
    push(&mut sim, 0, last + 1, &[f(-500)]); // a duplicate tick: the first copy wins
    steps(&mut sim, 40);
    let ticks = applied(&sim, 0);
    assert_eq!(input_at(&ticks, last + 1, 0), f(500));
    // neutral_after 500 ms = 30 ticks at 60 Hz.
    for t in last + 2..last + 31 {
        assert_eq!(
            input_at(&ticks, t, 0),
            f(500),
            "tick {t} repeats the last input"
        );
    }
    assert_eq!(input_at(&ticks, last + 31, 0), InputFrame::default());
    let missing: u32 = sim
        .steps
        .iter()
        .rev()
        .take(40)
        .map(|s| u32::from(s.inputs_missing))
        .sum();
    assert_eq!(missing, 39);
}

#[test]
fn input_frames_are_sanitized() {
    let mut sim = raw_room(RoomDefaults::default(), 3);
    let last = sim.room.tick();
    push(
        &mut sim,
        0,
        last + 1,
        &[InputFrame {
            buttons: 0xFFFF,
            move_x: i16::MIN,
            move_y: 0,
            aim: 1,
        }],
    );
    steps(&mut sim, 1);
    let got = input_at(&applied(&sim, 0), last + 1, 0);
    assert_eq!(
        got,
        rb_sim_netcode::sanitize(InputFrame {
            buttons: 0xFFFF,
            move_x: i16::MIN,
            move_y: 0,
            aim: 1
        })
    );
    assert_eq!(got.move_x, -32767);
}

#[test]
fn join_sends_welcome_then_state_then_relay() {
    let sim = raw_room(RoomDefaults::default(), 3);
    let log = sim.peers[0].outbox.drain();
    let t = tags(&log);
    // The Welcome is the first message of a session (§5.3.2), before any `MatchEvent`.
    assert_eq!(t[0], MsgTag::Welcome, "{t:?}");
    assert!(!t.contains(&MsgTag::MatchEvent), "{t:?}");
    let w: Welcome = decode_control(&log[0]).unwrap();
    assert_eq!(
        (w.slot, w.state_tick, w.hash_every, w.input_redundancy),
        (0, 1, 30, 2)
    );
    let chunks = t.iter().filter(|t| **t == MsgTag::StateChunk).count();
    assert_eq!(
        chunks,
        (w.state_len as usize).div_ceil(rb_sim_netcode::STATE_CHUNK_MAX)
    );
    assert!(t.ends_with(&[MsgTag::Relay, MsgTag::Relay]));
    assert_eq!(
        sim.effects[..2],
        [RoomEffect::Started, RoomEffect::PlayerConnected(0)]
    );
}

#[test]
fn hashes_ride_every_30th_tick() {
    let sim = raw_room(RoomDefaults::default(), 95);
    let log = sim.peers[0].outbox.drain();
    let r = replay(&log);
    let ticks: Vec<u32> = r.hashes.iter().map(|h| h.0).collect();
    assert_eq!(ticks, vec![30, 60, 90]);
    for (tick, room, mine) in r.hashes {
        assert_eq!(room, mine, "hash at {tick}");
    }
}

#[test]
fn a_second_join_replaces_the_session_with_a_kick() {
    let mut sim = raw_room(RoomDefaults::default(), 5);
    let old = sim.peers[0].outbox.clone();
    sim.raw(0);
    steps(&mut sim, 1);
    let log = old.drain();
    let kick: Kick = decode_control(log.last().unwrap()).unwrap();
    assert_eq!(kick.reason, KickReason::Replaced);
    // The new session gets a fresh Welcome and state; the slot stays in the world.
    let t = tags(&sim.peers[1].outbox.drain());
    assert!(t.contains(&MsgTag::Welcome) && t.contains(&MsgTag::StateChunk));
    assert_eq!(sim.room.connected(), 1);
    assert!(!sim.effects.contains(&RoomEffect::PlayerDisconnected(0)));
}

#[test]
fn a_stale_leave_is_ignored() {
    let mut sim = raw_room(RoomDefaults::default(), 5);
    let s = sim.peers[0].session;
    sim.room.leave(0, rb_sim_netcode::SessionId(s.0 + 100));
    assert_eq!(sim.room.connected(), 1);
    sim.room.leave(0, s);
    assert_eq!(sim.room.connected(), 0);
}

#[test]
fn grace_ends_in_a_leave_and_a_return_in_time_keeps_the_slot() {
    let d = RoomDefaults {
        reconnect_grace_ms: 1000,
        ..RoomDefaults::default()
    };
    let mut sim = raw_room(d, 5);
    sim.raw(1);
    steps(&mut sim, 5);
    // Slot 0 drops and comes back after 0.5 s: still in the world, no Leave.
    sim.peers[0].tx = None;
    steps(&mut sim, 30);
    let back = sim.raw(0);
    steps(&mut sim, 60);
    let ticks = applied(&sim, 1);
    assert!(ticks.iter().all(|t| t.has(0)), "slot 0 stayed in the world");
    assert!(ticks.iter().all(|t| t.sys().is_empty()));
    let _ = back;
    // Slot 0 drops for good: Leave after 1 s (60 ticks).
    let n = sim.peers.len();
    sim.peers[n - 1].tx = None;
    sim.peers[1].outbox.drain();
    steps(&mut sim, 70);
    let ticks = applied_from_relay(&sim, 1);
    let leave = ticks.iter().find(|t| !t.sys().is_empty()).expect("a Leave");
    assert_eq!(leave.sys(), &[rb_sim_netcode::SysCmd::Leave { slot: 0 }]);
    let dropped = sim.steps.len() as u32 - 70;
    assert!(
        (60..=62).contains(&(leave.tick - dropped)),
        "leave at {} after drop at {dropped}",
        leave.tick
    );
}

/// The relay frames in an outbox (no state transfer), decoded against a running `prev`.
fn applied_from_relay(sim: &Sim, i: usize) -> Vec<TickInputs> {
    let log: Vec<Bytes> = sim.peers[i]
        .outbox
        .0
        .lock()
        .unwrap()
        .q
        .iter()
        .cloned()
        .collect();
    let mut out = Vec::new();
    let mut prev: Option<TickInputs> = None;
    for m in log.iter().filter(|m| peek_tag(m) == Ok(MsgTag::Relay)) {
        let (_, mut r) = rb_sim_netcode::RelayReader::new(m).unwrap();
        // The first block of the capture is decoded against an "all repeated" base; only its
        // system commands and active set are needed here.
        let base = prev.unwrap_or(TickInputs {
            tick: r.next_tick() - 1,
            active: 0xFF,
            ..TickInputs::default()
        });
        let mut cur = TickInputs::default();
        let mut p = base;
        while r.next_block(&p, &mut cur).unwrap() {
            out.push(cur);
            p = cur;
        }
        prev = Some(p);
    }
    out
}

#[test]
fn an_empty_room_ends_aborted_and_closes() {
    let d = RoomDefaults {
        empty_close_ms: 500,
        ..RoomDefaults::default()
    };
    let mut sim = Sim::new(&ARENA8, d, 3);
    steps(&mut sim, 29);
    assert_eq!(sim.room.status(), RoomStatus::Running);
    steps(&mut sim, 2);
    assert_eq!(sim.room.status(), RoomStatus::Closed);
    let ended = sim.effects.iter().find_map(|e| match e {
        RoomEffect::MatchEnded(r) => Some(*r),
        _ => None,
    });
    let r = ended.expect("MatchEnded");
    assert!(r.aborted);
    assert_eq!(r.winner, None);
    let joined = sim.room.join(rb_game_room::JoinRequest {
        slot: 0,
        session: rb_sim_netcode::SessionId(99),
        user_id: [0; 16],
        resume_tick: None,
        input: rtrb::RingBuffer::new(4).1,
        outbox: Box::new(common::SimOutbox::new(4)),
    });
    assert_eq!(
        joined.err().map(|e| e.0),
        Some(rb_game_room::RoomJoinError::Closed)
    );
}

#[test]
fn join_checks_slot_and_roster() {
    let d = RoomDefaults::default();
    let mut roster = [None; 8];
    roster[1] = Some([9u8; 16]);
    let cfg =
        rb_game_room::RoomConfig::new(rb_sim_netcode::MatchId([1; 16]), &ARENA8, 1, roster, &d);
    let tl = std::sync::Arc::new(rb_sim_netcode::TickTimeline::new(0, 60));
    let mut room = rb_game_room::Room::new(cfg, tl).unwrap();
    let req = |slot, user| rb_game_room::JoinRequest {
        slot,
        session: rb_sim_netcode::SessionId(1),
        user_id: user,
        resume_tick: None,
        input: rtrb::RingBuffer::new(4).1,
        outbox: Box::new(common::SimOutbox::new(4)),
    };
    use rb_game_room::RoomJoinError::*;
    assert_eq!(room.join(req(8, [0; 16])).err().map(|e| e.0), Some(BadSlot));
    assert_eq!(
        room.join(req(1, [8; 16])).err().map(|e| e.0),
        Some(NotInRoster)
    );
    assert!(room.join(req(1, [9; 16])).is_ok());
    assert!(room.join(req(0, [3; 16])).is_ok()); // open slot
}

#[test]
fn a_full_outbox_catches_up_in_ranges_then_kicks_after_2s() {
    let mut sim = raw_room(RoomDefaults::default(), 10);
    sim.peers[0].outbox.drain();
    // Full for 20 ticks: frames are dropped, then the range is sent in frames of ≤ 16 ticks.
    sim.peers[0].outbox.set_full(true);
    steps(&mut sim, 20);
    let drops: u32 = sim
        .pubs
        .iter()
        .rev()
        .take(20)
        .map(|p| u32::from(p.drops))
        .sum();
    assert_eq!(drops, 20);
    sim.peers[0].outbox.set_full(false);
    steps(&mut sim, 1);
    let log = sim.peers[0].outbox.drain();
    let counts: Vec<u8> = log
        .iter()
        .filter(|m| peek_tag(m) == Ok(MsgTag::Relay))
        .map(|m| rb_sim_netcode::RelayReader::new(m).unwrap().0.count)
        .collect();
    assert_eq!(counts, vec![16, 5]);
    // Full for 2 s: Kick{SlowConsumer} (the kick goes out even into a full queue: it is refused,
    // the session is retired) and the slot disconnects.
    sim.peers[0].outbox.set_full(true);
    steps(&mut sim, 119);
    assert_eq!(sim.room.connected(), 1);
    steps(&mut sim, 2);
    assert_eq!(sim.room.connected(), 0);
    assert_eq!(sim.pubs.iter().map(|p| u32::from(p.kicks)).sum::<u32>(), 1);
    assert!(sim.effects.contains(&RoomEffect::PlayerDisconnected(0)));
}

#[test]
fn a_closed_outbox_disconnects() {
    let mut sim = raw_room(RoomDefaults::default(), 10);
    sim.peers[0].outbox.close();
    steps(&mut sim, 1);
    assert_eq!(sim.room.connected(), 0);
    assert!(sim.effects.contains(&RoomEffect::PlayerDisconnected(0)));
}

#[test]
fn a_resync_request_gets_a_fresh_state_without_a_welcome() {
    let mut sim = raw_room(RoomDefaults::default(), 10);
    sim.peers[0].outbox.drain();
    let r = rb_sim_netcode::ResyncRequest {
        reason: rb_sim_netcode::ResyncReason::Desync,
        tick: 10,
        client_hash: 1,
    };
    assert!(
        sim.peers[0]
            .tx
            .as_mut()
            .unwrap()
            .push(Inbound::Resync(r))
            .is_ok()
    );
    steps(&mut sim, 2);
    let log = sim.peers[0].outbox.drain();
    let t = tags(&log);
    assert!(!t.contains(&MsgTag::Welcome));
    let first: StateChunk<'_> =
        decode_control(&log[t.iter().position(|t| *t == MsgTag::StateChunk).unwrap()]).unwrap();
    assert_eq!((first.offset, first.state_tick), (0, 11));
    assert!(
        sim.effects
            .contains(&RoomEffect::Desync { slot: 0, tick: 10 })
    );
    // A second desync report within 10 s: no second effect.
    assert!(
        sim.peers[0]
            .tx
            .as_mut()
            .unwrap()
            .push(Inbound::Resync(r))
            .is_ok()
    );
    steps(&mut sim, 2);
    assert_eq!(
        sim.effects
            .iter()
            .filter(|e| matches!(e, RoomEffect::Desync { .. }))
            .count(),
        1
    );
}

/// `needs_state` after the relay range left the applied ring: the room sends the state on its
/// own (no Welcome), the client must take it (see `client_e2e.rs` for the client side).
#[test]
fn a_gap_past_the_applied_ring_sends_state_chunks() {
    let mut sim = raw_room(RoomDefaults::default(), 10);
    sim.peers[0].outbox.drain();
    sim.peers[0].outbox.set_full(true);
    steps(&mut sim, 70); // > 64 applied ticks, < 2 s
    sim.peers[0].outbox.set_full(false);
    steps(&mut sim, 3);
    let log = sim.peers[0].outbox.drain();
    let t = tags(&log);
    assert!(!t.contains(&MsgTag::Welcome));
    let first = t
        .iter()
        .position(|t| *t == MsgTag::StateChunk)
        .expect("a state chunk");
    let c: StateChunk<'_> = decode_control(&log[first]).unwrap();
    assert_eq!(c.offset, 0);
    // After the state, the relay continues from the state tick.
    let relay = t
        .iter()
        .skip(first)
        .position(|t| *t == MsgTag::Relay)
        .expect("relay after the state")
        + first;
    let (h, r) = rb_sim_netcode::RelayReader::new(&log[relay]).unwrap();
    assert_eq!(r.next_tick(), c.state_tick + 1);
    assert!(h.newest_tick > c.state_tick);
}

#[test]
fn match_end_is_kept_until_sent_and_scores_are_kills() {
    let mut sim = Sim::new(&SHORT, RoomDefaults::default(), 5);
    sim.raw(0);
    sim.raw(1);
    let mut logs = [Vec::new(), Vec::new()];
    for _ in 0..300 {
        sim.now = sim.now.max(sim.room.next_deadline_us());
        sim.room.step(sim.now);
        sim.room.publish();
        while sim.room.retired().is_some() {}
        // Effects are not taken: they pile up in the bounded queue (32) and the newest drop.
        for (i, log) in logs.iter_mut().enumerate() {
            log.extend(sim.peers[i].outbox.drain());
        }
    }
    assert!(matches!(
        sim.room.status(),
        RoomStatus::Ending { until_tick: 420 }
    ));
    let mut got = Vec::new();
    while let Some(e) = sim.room.peek_effect() {
        got.push(*e);
        sim.room.effect_sent();
    }
    let ended = got.iter().find_map(|e| match e {
        RoomEffect::MatchEnded(r) => Some(*r),
        _ => None,
    });
    let r = ended.expect("MatchEnded is never dropped");
    assert_eq!((r.end_tick, r.aborted, r.mode), (300, false, 1));
    assert_eq!(r.roster[0], Some([1; 16]));
    // Every client got MatchEvent::Ended once.
    for (i, log) in logs.iter_mut().enumerate() {
        log.extend(sim.peers[i].outbox.drain());
        let ends = log
            .iter()
            .filter(|m| {
                matches!(
                    decode_control::<rb_sim_netcode::MatchEvent>(m),
                    Ok(rb_sim_netcode::MatchEvent::Ended { .. })
                )
            })
            .count();
        assert_eq!(ends, 1);
    }
    // Ending lasts 2 s, then the room closes.
    for _ in 0..120 {
        sim.step_room();
    }
    assert_eq!(sim.room.status(), RoomStatus::Closed);
}

/// A writer that frees one outbox slot per tick through the Ending phase (a starved io thread):
/// the relay (or the delta) of each Ending tick took that slot and `Ended` never went out before
/// the room closed, so the client saw a close without a match end (the L3 1 h soak's 10
/// disconnects). `Ended` now goes right after the end tick's frame.
#[test]
fn ended_goes_out_through_a_slow_writer() {
    for mode in [&SHORT, &SHORT_SYNC] {
        let mut sim = Sim::new(mode, RoomDefaults::default(), 5);
        sim.raw(0);
        let end = mode.match_ticks;
        let mut got = Vec::new();
        let mut closed_at = None;
        for _ in 0..end + 400 {
            sim.now = sim.now.max(sim.room.next_deadline_us());
            sim.room.step(sim.now);
            sim.room.publish();
            while sim.room.retired().is_some() {}
            let t = sim.room.tick();
            let out = &sim.peers[0].outbox;
            if t + 20 < end {
                got.extend(out.drain());
            } else {
                // A depth-4 outbox, full, that the writer then drains by one frame per tick.
                out.set_cap(4);
                if t + 10 >= end {
                    got.extend(out.pop());
                }
            }
            if sim.room.status() == RoomStatus::Closed {
                closed_at = Some(t);
                break;
            }
        }
        assert!(
            closed_at.is_some(),
            "{}: the room closes after Ending",
            mode.name
        );
        let ended = got.iter().position(|m| {
            matches!(
                decode_control::<rb_sim_netcode::MatchEvent>(m),
                Ok(rb_sim_netcode::MatchEvent::Ended { .. })
            )
        });
        let ended = ended.unwrap_or_else(|| panic!("{}: Ended before the close", mode.name));
        // In order: the frames before it reach the end tick.
        let newest = got[..ended]
            .iter()
            .filter_map(|m| match peek_tag(m) {
                Ok(MsgTag::Relay) => {
                    Some(rb_sim_netcode::RelayReader::new(m).unwrap().0.newest_tick)
                }
                Ok(MsgTag::StateDelta) => Some(rb_sim_netcode::DeltaReader::new(m).unwrap().0.tick),
                _ => None,
            })
            .max();
        assert_eq!(newest, Some(end), "{}", mode.name);
    }
}

/// §5.3.3: the arena reserves before a publish, so a buffer filled by multi-frame publishes is
/// reclaimed once the writers dropped the frames (the reserve mid-publish never could be).
#[test]
fn the_arena_is_reclaimed_between_publishes() {
    let mut a = rb_game_room::FrameArena::new(16 * 1024);
    for _ in 0..2_000 {
        a.begin(8 * 1200);
        let frames: Vec<Bytes> = (0..8)
            .map(|_| a.frame(1200, |b| Ok(b.len().min(700))).unwrap())
            .collect();
        drop(frames);
    }
    assert_eq!(a.take_grew(), 0);
}

/// Found by the first loadbot run: a joiner got the `PlayerConnected` of its own join before its
/// `Welcome`, so a strict client (the load bot) saw a session that did not start with `Welcome`.
#[test]
fn a_joiner_gets_welcome_first_and_the_others_get_its_player_connected() {
    let mut sim = raw_room(RoomDefaults::default(), 3);
    let _ = sim.peers[0].outbox.drain();
    sim.raw(1);
    steps(&mut sim, 2);
    let joiner = tags(&sim.peers[1].outbox.drain());
    assert_eq!(joiner[0], MsgTag::Welcome, "{joiner:?}");
    assert!(!joiner.contains(&MsgTag::MatchEvent), "{joiner:?}");
    let first = sim.peers[0].outbox.drain();
    let ev = first
        .iter()
        .find(|m| peek_tag(m) == Ok(MsgTag::MatchEvent))
        .map(|m| decode_control::<rb_sim_netcode::MatchEvent>(m).unwrap());
    assert_eq!(
        ev,
        Some(rb_sim_netcode::MatchEvent::PlayerConnected { slot: 1 })
    );
}
