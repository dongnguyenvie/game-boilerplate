//! Real `ClientSession`s against a real `Room` over a simulated network (server.md §10 T3 §8
//! test, T8, and the PR #12 follow-ups): relay replay hashes, the client taking a state the
//! room sends on its own while Running, session resume, 100 ms latency without snapping, state
//! sync at 30 Hz, the room's no-alloc rule with clients attached, and the T8 lead and stall
//! cases.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

mod common;

use common::{ARENA8, Net, OPEN, SYNC8, Sim, busy_input, replay};
use rb_game_room::{RoomDefaults, RoomEffect};
use rb_sim_netcode::client::ClientState;
use rb_sim_netcode::{MsgTag, Welcome, decode_control, peek_tag};

fn running(sim: &Sim, i: usize) -> bool {
    *sim.peers[i].client.state() == ClientState::Running
}

fn assert_clean(sim: &Sim) {
    for (i, p) in sim.peers.iter().enumerate() {
        assert!(
            p.decode_errors.is_empty(),
            "peer {i}: {:?}",
            p.decode_errors
        );
        assert!(
            !matches!(p.client.state(), ClientState::Closed(_)),
            "peer {i} closed: {:?}",
            p.client.state()
        );
    }
    let desyncs: Vec<_> = sim
        .effects
        .iter()
        .filter(|e| matches!(e, RoomEffect::Desync { .. }))
        .collect();
    assert!(desyncs.is_empty(), "{desyncs:?}");
}

/// §8: lag, jitter, input loss, a late joiner and a drop/rejoin. The stream one client got,
/// replayed on a fresh `World` with nothing but `to_commands`, gives the room's hash at every
/// hash tick; every client confirms the same hashes (no desync resync).
#[test]
fn relay_under_lag_jitter_and_loss_replays_to_the_room_hashes() {
    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 0xC0FFEE);
    let nets = [
        Net::wan(30, 10, 0),
        Net::wan(80, 20, 5),
        Net::wan(15, 40, 2),
        Net::wan(120, 5, 1),
    ];
    for (slot, net) in nets.iter().enumerate().take(3) {
        sim.connect(slot as u8, *net, busy_input);
    }
    sim.run_ms(4_000);
    sim.connect(3, nets[3], busy_input); // late join
    sim.run_ms(4_000);
    sim.drop_link(1);
    sim.run_ms(1_500);
    sim.reconnect(1);
    sim.run_ms(10_000);

    assert_clean(&sim);
    for i in 0..sim.peers.len() {
        assert!(
            running(&sim, i),
            "peer {i}: {:?}",
            sim.peers[i].client.state()
        );
        let s = sim.peers[i].client.stats();
        assert_eq!(s.resyncs, 0, "peer {i}: {s:?}");
        assert!(
            sim.room.tick() - s.confirmed_tick < 20,
            "peer {i} confirmed {} at room {}",
            s.confirmed_tick,
            sim.room.tick()
        );
    }
    let r = replay(&sim.peers[0].log);
    assert!(r.hashes.len() >= 35, "{} hash ticks", r.hashes.len());
    for (tick, room, mine) in &r.hashes {
        assert_eq!(room, mine, "tick {tick}");
    }
    // Inputs were lost on the way up and repeat-last covered them; nobody stalled for long.
    assert!(sim.peers[1].lost > 0);
    let late: u32 = sim.steps.iter().map(|s| u32::from(s.inputs_late)).sum();
    let missing: u32 = sim.steps.iter().map(|s| u32::from(s.inputs_missing)).sum();
    eprintln!(
        "§8 run: {} ticks, {} hash checks, late {late}, missing {missing}, rollbacks {:?}",
        sim.room.tick(),
        r.hashes.len(),
        sim.peers
            .iter()
            .map(|p| p.client.stats().rollbacks)
            .collect::<Vec<_>>()
    );
}

/// D11: bots in slots 2..8 run inside every peer's sim. Two humans under lag and loss (one joins
/// late, so it starts from a state with the bots mid-match), the relay carries no bot input,
/// the direct replay gives the room's hashes and nobody resyncs. A session cannot take a bot slot.
#[test]
fn bots_fill_free_slots_and_every_peer_agrees() {
    use rb_sim_contract::player_flags;
    let bots = 0b1111_1100;
    let mut sim = Sim::with_bots(&ARENA8, RoomDefaults::default(), 0xB075, bots);
    sim.connect(0, Net::wan(40, 15, 3), busy_input);
    sim.run_ms(3_000);
    sim.connect(1, Net::wan(90, 25, 2), busy_input);
    sim.run_ms(8_000);

    assert_clean(&sim);
    for i in 0..sim.peers.len() {
        assert!(running(&sim, i), "peer {i}");
        assert_eq!(sim.peers[i].client.stats().resyncs, 0, "peer {i}");
    }
    let r = replay(&sim.peers[1].log);
    assert!(r.hashes.len() >= 10, "{} hash ticks", r.hashes.len());
    for (tick, room, mine) in &r.hashes {
        assert_eq!(room, mine, "tick {tick}");
    }
    assert!(
        r.ticks.iter().all(|t| t.active & bots == 0),
        "bot input relayed"
    );
    let players = r.world.players();
    for p in 2..8 {
        assert!(
            players.has(p, player_flags::CONNECTED | player_flags::BOT),
            "slot {p}"
        );
    }
    assert!(!players.has(0, player_flags::BOT));
    // The bots play: someone died.
    assert!(players.deaths.iter().sum::<u32>() > 0);
    // A bot slot is never joinable.
    let (_tx, rx) = rtrb::RingBuffer::new(4);
    let req = rb_game_room::JoinRequest {
        slot: 5,
        session: rb_sim_netcode::SessionId(999),
        user_id: [9; 16],
        resume_tick: None,
        input: rx,
        outbox: Box::new(common::SimOutbox::new(4)),
    };
    assert!(matches!(
        sim.room.join(req),
        Err((rb_game_room::RoomJoinError::NotInRoster, _))
    ));
}

/// Open room (docs/specs/open-room.md): 8 bots at tick 0; a session takes a bot slot over and
/// loads the full state, a second one sees the first, a leaving human's slot goes back to a bot
/// at once (explicit leave) or after the 10 s grace (timeout), and every peer agrees.
#[test]
fn open_room_humans_take_bot_slots_over_and_give_them_back() {
    use rb_sim_contract::player_flags;
    let mut sim = Sim::with_bots(&OPEN, RoomDefaults::default(), 0x0BE7, 0xFF);
    sim.run_ms(1_000);
    let a = sim.connect(3, Net::wan(40, 10, 1), busy_input);
    sim.run_ms(3_000);
    let b = sim.connect(5, Net::wan(60, 15, 1), busy_input);
    sim.run_ms(4_000);
    assert_clean(&sim);
    for i in [a, b] {
        assert!(running(&sim, i), "peer {i}");
        assert_eq!(sim.peers[i].client.stats().resyncs, 0, "peer {i}");
    }
    let r = replay(&sim.peers[b].log);
    for (tick, room, mine) in &r.hashes {
        assert_eq!(room, mine, "tick {tick}");
    }
    let players = r.world.players();
    for p in 0..8 {
        let bot = players.has(p, player_flags::BOT);
        assert!(players.is_connected(p), "slot {p}");
        assert_eq!(bot, p != 3 && p != 5, "slot {p}");
    }
    assert_eq!(sim.room.seats(), 1 << 3 | 1 << 5);

    // A leaves: the slot is a bot again within a few ticks; B sees it.
    sim.peers[a]
        .tx
        .as_mut()
        .unwrap()
        .push(rb_sim_netcode::Inbound::Leave)
        .unwrap();
    sim.run_ms(50);
    sim.peers[a].run = false;
    sim.drop_link(a);
    sim.run_ms(1_000);
    assert_eq!(sim.room.seats(), 1 << 5);
    assert!(running(&sim, b));
    let r = replay(&sim.peers[b].log);
    for (tick, room, mine) in &r.hashes {
        assert_eq!(room, mine, "tick {tick}");
    }
    assert!(
        r.world
            .players()
            .has(3, player_flags::CONNECTED | player_flags::BOT)
    );

    // B times out: the 10 s grace, then a bot.
    sim.peers[b].run = false;
    sim.drop_link(b);
    sim.run_ms(9_000);
    assert_eq!(sim.room.seats(), 1 << 5, "inside the grace");
    sim.run_ms(2_000);
    assert_eq!(sim.room.seats(), 0);

    // A new human takes slot 3 again (from the bot that came back) and sees 8 players.
    let c = sim.connect(3, Net::wan(30, 5, 0), busy_input);
    sim.run_ms(3_000);
    assert!(running(&sim, c));
    let r = replay(&sim.peers[c].log);
    for (tick, room, mine) in &r.hashes {
        assert_eq!(room, mine, "tick {tick}");
    }
    let players = r.world.players();
    assert!((0..8).all(|p| players.is_connected(p)));
    assert!(!players.has(3, player_flags::BOT));
    assert!(players.has(5, player_flags::BOT));

    let seats: Vec<u8> = sim
        .effects
        .iter()
        .filter_map(|e| match e {
            RoomEffect::Seats(m) => Some(*m),
            _ => None,
        })
        .collect();
    assert_eq!(seats, [0, 1 << 3, 1 << 3 | 1 << 5, 1 << 5, 0, 1 << 3]);
}

/// PR #12: the room sends `StateChunk`s with no Welcome when a client's relay range left the
/// applied ring. A Running client must take them (Resyncing → Running), not close.
#[test]
fn client_takes_a_state_the_room_sends_while_running() {
    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 3);
    sim.connect(0, Net::wan(20, 2, 0), busy_input);
    sim.connect(1, Net::wan(20, 2, 0), busy_input);
    sim.run_ms(2_000);
    assert!(running(&sim, 0));
    // A slow reader for 70 ticks (> the 64-tick applied ring, < the 2 s kick).
    sim.peers[0].outbox.set_full(true);
    sim.run_ms(70 * 1000 / 60 + 20);
    sim.peers[0].outbox.set_full(false);
    let before = sim.peers[0].log.len();
    sim.run_ms(3_000);
    let after = &sim.peers[0].log[before..];
    let tags: Vec<MsgTag> = after.iter().map(|m| peek_tag(m).unwrap()).collect();
    assert!(
        tags.contains(&MsgTag::StateChunk) && !tags.contains(&MsgTag::Welcome),
        "{tags:?}"
    );
    assert_clean(&sim);
    assert!(running(&sim, 0), "{:?}", sim.peers[0].client.state());
    assert_eq!(sim.peers[0].client.stats().resyncs, 1);
    assert_eq!(sim.peers[1].client.stats().resyncs, 0);
    assert!(sim.room.tick() - sim.peers[0].client.confirmed_tick() < 20);
}

/// §5.3.4 session resume: the transport drops, the client says Hello with its confirmed tick,
/// the room relays from there (Welcome with no state) and the client never reloads.
#[test]
fn session_resume_relays_from_the_confirmed_tick() {
    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 9);
    sim.connect(0, Net::wan(40, 5, 0), busy_input);
    sim.connect(1, Net::wan(40, 5, 0), busy_input);
    sim.run_ms(3_000);
    let before = sim.peers[0].client.confirmed_tick();
    sim.drop_link(0);
    sim.run_ms(400); // ≈ 24 ticks, inside the applied ring
    let resume = sim.reconnect(0).expect("Hello.resume_tick");
    assert!(resume >= before);
    let from = sim.peers[0].log.len();
    sim.run_ms(3_000);
    let w = sim.peers[0].log[from..]
        .iter()
        .find(|m| peek_tag(m) == Ok(MsgTag::Welcome))
        .map(|m| decode_control::<Welcome>(m).unwrap())
        .expect("a Welcome");
    assert_eq!((w.state_len, w.state_tick), (0, resume));
    assert!(
        !sim.peers[0].log[from..]
            .iter()
            .any(|m| peek_tag(m) == Ok(MsgTag::StateChunk))
    );
    assert_clean(&sim);
    assert!(running(&sim, 0));
    assert_eq!(sim.peers[0].client.stats().resyncs, 0);
    let r = replay(&sim.peers[1].log);
    assert!(r.hashes.iter().all(|(_, a, b)| a == b));
}

/// T10 found it in the browser: a resume restarted the client off its lead target and it took
/// ~3 s of stalls or late inputs to settle. Three causes (docs/decisions.md): the clock samples
/// were reset (no RTT, ~RTT late); the catch-up count ignored the ticks the resent backlog
/// confirms past the prediction (~10 ticks early) and was capped at max_predict; and the room's
/// lead window still held the backlog's late inputs, so the client snapped on it.
#[test]
fn a_resume_at_100_ms_rtt_restarts_on_time() {
    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 17);
    sim.connect(0, Net::wan(50, 0, 0), busy_input);
    sim.connect(1, Net::wan(50, 0, 0), busy_input);
    sim.run_ms(3_000);
    sim.drop_link(0);
    sim.run_ms(400);
    sim.reconnect(0).expect("Hello.resume_tick");
    let stalls0 = sim.peers[0].client.stats().stalls;
    let steps0 = sim.steps.len();
    sim.run_ms(3_000);
    let late: u32 = sim.steps[steps0..]
        .iter()
        .map(|s| u32::from(s.inputs_late))
        .sum();
    let s = sim.peers[0].client.stats();
    eprintln!(
        "resume at 100 ms RTT: stalls {}, late inputs {late}, lead {} us (target {})",
        s.stalls - stalls0,
        s.lead_us,
        s.lead_target_us
    );
    assert_clean(&sim);
    assert!(running(&sim, 0));
    assert_eq!(s.resyncs, 0);
    assert!(s.stalls - stalls0 < 20, "stalls {}", s.stalls - stalls0);
    assert!(late < 10, "late inputs after the resume: {late}");
}

/// A resume the ring cannot serve (away longer than the applied ring) falls back to a full state.
#[test]
fn a_late_resume_gets_a_full_state() {
    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 9);
    sim.connect(0, Net::wan(20, 0, 0), busy_input);
    sim.connect(1, Net::wan(20, 0, 0), busy_input);
    sim.run_ms(2_000);
    sim.drop_link(0);
    sim.run_ms(2_000); // 120 ticks
    sim.reconnect(0).expect("Hello.resume_tick");
    let from = sim.peers[0].log.len();
    sim.run_ms(2_000);
    let w = sim.peers[0].log[from..]
        .iter()
        .find(|m| peek_tag(m) == Ok(MsgTag::Welcome))
        .map(|m| decode_control::<Welcome>(m).unwrap())
        .unwrap();
    assert!(w.state_len > 0);
    assert_clean(&sim);
    assert!(running(&sim, 0));
}

/// The native half of the T10 latency check: 100 ms each way, 10 ms jitter. After the clock
/// settles, the own player never jumps more than its speed allows (no visible snap), the lead
/// controller does not snap, and rollbacks stay within max_predict.
#[test]
fn hundred_ms_latency_has_no_visible_snapping() {
    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 21);
    sim.connect(0, Net::wan(100, 10, 0), busy_input);
    sim.connect(1, Net::wan(100, 10, 0), busy_input);
    sim.run_ms(3_000); // settle
    let snaps0 = sim.peers[0].client.stats().snaps;
    let per_tick = 6.0 / 60.0; // Tuning.player_speed per tick
    let mut last: Option<(u32, f32, f32)> = None;
    let mut worst = 0.0f32;
    let mut bad = 0;
    let mut frames = 0;
    for _ in 0..10_000 {
        sim.tick_ms();
        let c = &sim.peers[0].client;
        let Some(w) = c.world() else { continue };
        let pl = w.players();
        let alive = pl.flags[0] & rb_sim_contract::frame::player_flags::ALIVE != 0;
        let now = (c.predicted_tick(), pl.x[0], pl.y[0]);
        if let Some((t0, x0, y0)) = last
            && now.0 > t0
            && alive
        {
            frames += 1;
            let d = ((now.1 - x0).powi(2) + (now.2 - y0).powi(2)).sqrt();
            let allowed = 2.0 * per_tick * (now.0 - t0) as f32 + 1e-3;
            worst = worst.max(d / (per_tick * (now.0 - t0) as f32));
            if d > allowed {
                bad += 1;
            }
        }
        last = if alive { Some(now) } else { None };
    }
    let s = *sim.peers[0].client.stats();
    eprintln!(
        "100 ms: frames {frames}, own jumps > 2x speed {bad}, worst {worst:.2}x speed, snaps {}, rollbacks {}, max depth {}, rtt {} us, lead {} us (target {})",
        s.snaps - snaps0,
        s.rollbacks,
        s.max_depth,
        s.rtt_us,
        s.lead_us,
        s.lead_target_us
    );
    assert_clean(&sim);
    assert!(frames > 500);
    assert_eq!(bad, 0, "own player snapped");
    assert_eq!(s.snaps, snaps0, "lead snapped after settling");
    assert_eq!(s.resyncs, 0);
    assert!(s.max_depth <= 16);
    assert!((190_000..240_000).contains(&s.rtt_us), "rtt {}", s.rtt_us);
}

/// arena8-sync: the client runs from `StateDelta`s at 30 Hz (the "sync header" path), the own
/// entity is always in the frame and the replica follows the room.
#[test]
fn state_sync_clients_follow_the_room_at_30hz() {
    let mut sim = Sim::new(&SYNC8, RoomDefaults::default(), 4);
    for slot in 0..8 {
        sim.connect(slot, Net::wan(30, 10, 1), busy_input);
    }
    sim.run_ms(6_000);
    assert_clean(&sim);
    for i in 0..8 {
        assert!(running(&sim, i), "{:?}", sim.peers[i].client.state());
        let c = &sim.peers[i].client;
        let rep = c.replica().expect("replica");
        assert_eq!(usize::from(rep.own_id()), i);
        assert!(
            sim.room.tick() - c.confirmed_tick() <= 6,
            "{} vs {}",
            c.confirmed_tick(),
            sim.room.tick()
        );
        let deltas = sim.peers[i]
            .log
            .iter()
            .filter(|m| peek_tag(m) == Ok(MsgTag::StateDelta))
            .count();
        assert!(deltas > 150, "{deltas} deltas");
    }
    let bytes: u64 = sim.pubs.iter().map(|p| u64::from(p.bytes)).sum();
    let secs = sim.room.tick() as f64 / 30.0;
    let per_client = bytes as f64 / secs / 8.0;
    eprintln!("arena8-sync: {:.0} B/s per client down", per_client);
    assert!(per_client < 8_000.0, "{per_client} B/s per client");
}

/// §7: `step` + `publish` do not allocate once warm, with eight clients on a WAN (relay) or
/// eight state-sync clients.
#[test]
fn room_step_and_publish_do_not_allocate_with_clients() {
    for (mode, ms) in [(&ARENA8, 3_000u64), (&SYNC8, 3_000)] {
        let mut sim = Sim::new(mode, RoomDefaults::default(), 8);
        for slot in 0..8 {
            sim.connect(slot, Net::wan(40, 15, 2), busy_input);
        }
        sim.run_ms(ms);
        sim.count_allocs = true;
        sim.run_ms(10_000);
        assert_clean(&sim);
        let grew: Vec<u32> = sim
            .pubs
            .iter()
            .enumerate()
            .filter(|(_, p)| p.arena_grew)
            .map(|(i, _)| i as u32 + 1)
            .collect();
        assert_eq!(
            sim.room_allocs, 0,
            "{}: allocations at {:?}, arena grew at {grew:?}",
            mode.name, sim.alloc_ticks
        );
    }
}

#[test]
fn the_counting_allocator_sees_allocations() {
    let info = allocation_counter::measure(|| drop(std::hint::black_box(vec![0u8; 64])));
    assert!(info.count_total > 0);
}

/// T8: client clocks ±200 ppm off, 0–40 ms jitter, 20–200 ms RTT. After 2 s the lead feedback
/// is non-negative at p99 (inputs reach the room before their tick), the room sees no late input
/// after settling, and no lead snap fires after it.
#[test]
fn lead_settles_under_drift_jitter_and_rtt() {
    for (k, (ppm, rtt_ms, jitter_ms)) in [
        (200, 20, 0),
        (-200, 20, 40),
        (200, 200, 40),
        (-200, 200, 0),
        (0, 100, 20),
    ]
    .into_iter()
    .enumerate()
    {
        let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 50 + k as u64);
        // A 100 µs clock: at 1 ms the lead moves in whole-ms steps and never settles.
        sim.step_us = 100;
        for slot in 0..2 {
            let i = sim.connect(slot, Net::wan(rtt_ms / 2, jitter_ms / 2, 0), busy_input);
            sim.peers[i].drift_ppm = if slot == 0 { ppm } else { -ppm };
        }
        sim.run_ms(2_000);
        let late0: u32 = sim.steps.iter().map(|s| u32::from(s.inputs_late)).sum();
        let snaps0: Vec<u32> = sim.peers.iter().map(|p| p.client.stats().snaps).collect();
        let steps0 = sim.steps.len();
        let mut leads: Vec<Vec<i32>> = vec![Vec::new(); 2];
        let mut errors: Vec<Vec<i32>> = vec![Vec::new(); 2];
        for _ in 0..100_000 {
            sim.tick_ms();
            for (i, p) in sim.peers.iter().enumerate() {
                let s = p.client.stats();
                leads[i].push(s.lead_us);
                errors[i].push((s.lead_us - s.lead_target_us).abs());
            }
        }
        let late: u32 = sim.steps[steps0..]
            .iter()
            .map(|s| u32::from(s.inputs_late))
            .sum();
        for i in 0..2 {
            leads[i].sort_unstable();
            errors[i].sort_unstable();
            let p01 = leads[i][leads[i].len() / 100];
            let l50 = leads[i][leads[i].len() / 2];
            let l99 = leads[i][leads[i].len() * 99 / 100];
            let e50 = errors[i][errors[i].len() / 2];
            let s = sim.peers[i].client.stats();
            eprintln!(
                "drift {:+} ppm, rtt {rtt_ms} ms, jitter {jitter_ms} ms, peer {i}: lead p1/p50/p99 {p01}/{l50}/{l99} us, |error| p50 {e50} us, target {} us, rate {:.4}, snaps after 2 s {}, late before/after 2 s {late0}/{late}",
                sim.peers[i].drift_ppm,
                s.lead_target_us,
                s.rate,
                s.snaps - snaps0[i],
            );
            assert!(p01 >= 0, "lead below zero at p99: {p01} us");
            assert!(e50 <= 3_000, "lead error p50 {e50} us after 2 s");
            assert_eq!(s.snaps, snaps0[i], "a lead snap after settling");
        }
        assert_eq!(late, 0, "late inputs after settling");
        assert_clean(&sim);
    }
}

/// T8: with the server stream held, the client predicts at most its window (16 ticks at LAN
/// RTT, the floor; it widens with the RTT up to `max_predict`) and then stalls; once the stream flows again it catches up and matches the room's hashes (no resync).
#[test]
fn prediction_stalls_at_max_predict_and_recovers() {
    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 60);
    sim.connect(0, Net::LAN, busy_input);
    sim.connect(1, Net::LAN, busy_input);
    sim.run_ms(1_500);
    assert!(running(&sim, 0));
    let stalls0 = sim.peers[0].client.stats().stalls;
    sim.peers[0].hold_down = true;
    let mut deepest = 0;
    for _ in 0..1_000 {
        sim.tick_ms();
        let c = &sim.peers[0].client;
        deepest = deepest.max(c.predicted_tick() - c.confirmed_tick());
    }
    let s = *sim.peers[0].client.stats();
    eprintln!(
        "held 1 s: deepest prediction {deepest} ticks, stalls {}",
        s.stalls - stalls0
    );
    assert!(
        deepest <= 16,
        "predicted {deepest} ticks past the confirmed one"
    );
    assert!(deepest >= 8, "{deepest}");
    assert!(s.stalls > stalls0, "the client never stalled");
    sim.peers[0].hold_down = false;
    sim.run_ms(3_000);
    let c = &sim.peers[0].client;
    assert!(running(&sim, 0));
    assert!(sim.room.tick() - c.confirmed_tick() <= 16);
    assert_clean(&sim);
}

/// T9 (`docs/specs/server.md` §10): one client of a lag/jitter/loss run with a late join, as
/// `tests/fixtures/net-replay.txt`: every message it got and every `advance` with its input, ticks
/// stepped, predicted tick and world hash. `scripts/check-wasm-hash.mjs` replays it through the
/// wasm `NetSim` and must get the same hashes; here the native run must still write the same file.
/// Remade with `UPDATE_GOLDEN=1 cargo test -p rb_game_room --test client_e2e net_replay`.
#[test]
fn net_replay_fixture_for_the_wasm_client() {
    use std::fmt::Write as _;

    use common::TraceEvent;
    use rb_sim_netcode::WIRE_FINGERPRINT;

    let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 0x7E9);
    sim.connect(0, Net::wan(30, 10, 0), busy_input);
    let me = sim.connect(1, Net::wan(15, 40, 2), busy_input);
    let hello_us = sim.now;
    sim.peers[me].trace = Some(Vec::new());
    sim.run_ms(3_000);
    sim.connect(2, Net::wan(80, 20, 5), busy_input); // a Join in the relay
    sim.run_ms(3_000);
    assert_clean(&sim);
    assert!(running(&sim, me));
    let s = *sim.peers[me].client.stats();
    assert_eq!(s.resyncs, 0, "{s:?}");
    assert!(s.rollbacks > 10, "the replay must roll back: {s:?}");

    let ms = |us: u64| {
        assert_eq!(us % 1_000, 0, "whole ms: the wasm API takes f64 ms");
        us / 1_000
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# T9 net replay: client_e2e.rs net_replay_fixture_for_the_wasm_client. Times in ms.\n\
         # hello <ms> <ticket hex> <fingerprint hex> | msg <ms> <hex> | in <ms> <command words>\n\
         # (the input from then on) | adv <ms> <stepped> <predicted tick> <hash hex> (calls that\n\
         # stepped; `advance` runs every ms) | end <last ms> <confirmed tick> <rollbacks> <resyncs>"
    );
    let hex = |b: &[u8]| {
        b.iter().fold(String::new(), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
    };
    let _ = writeln!(
        out,
        "hello {} {} {WIRE_FINGERPRINT:016x}",
        ms(hello_us),
        hex(b"ticket")
    );
    let mut last = None;
    let mut advances = 0;
    for e in sim.peers[me].trace.as_ref().unwrap() {
        match e {
            TraceEvent::Message(t, m) => {
                let _ = writeln!(out, "msg {} {}", ms(*t), hex(m));
            }
            TraceEvent::Advance(t, input, stepped, tick, hash) => {
                let c = input.to_command(1);
                let words = [c.head, c.buttons, c.move_xy, c.aim];
                if last != Some(words) {
                    let [a, b, c, d] = words;
                    let _ = writeln!(out, "in {} {a} {b} {c} {d}", ms(*t));
                    last = Some(words);
                }
                if *stepped > 0 {
                    advances += 1;
                    let _ = writeln!(out, "adv {} {stepped} {tick} {hash:016x}", ms(*t));
                }
            }
        }
    }
    let end = ms(sim.now);
    let _ = writeln!(
        out,
        "end {end} {} {} {}",
        s.confirmed_tick, s.rollbacks, s.resyncs
    );
    assert!(advances > 300, "{advances} stepping advances");

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/net-replay.txt");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")).unwrap();
        std::fs::write(path, &out).unwrap();
    }
    let committed =
        std::fs::read_to_string(path).expect("tests/fixtures/net-replay.txt (UPDATE_GOLDEN=1)");
    assert!(
        committed == out,
        "the native client no longer reproduces net-replay.txt: a netcode, sim or room change \
         (remake with UPDATE_GOLDEN=1 if intended, the wasm check replays the new file)"
    );
    eprintln!(
        "net replay: {} lines, {advances} stepping advances, {} rollbacks",
        out.lines().count(),
        s.rollbacks
    );
}

/// The latency matrix (`docs/performance.md`, netcode at real-world RTT): four clients on the
/// same TCP path at 50, 150 and 300 ms RTT with jitter and 1 % retransmits; per path the stalls,
/// rollbacks and their depth, the inputs that reached the room late, and the client's input delay
/// and window. Measurement only: `cargo test --release -p rb_game_room --test client_e2e
/// latency_matrix -- --ignored --nocapture`.
#[test]
#[ignore = "measurement"]
fn latency_matrix() {
    const PEERS: usize = 4;
    const SECS: u64 = 120;
    eprintln!(
        "| RTT ms | jitter ms | retx % | frozen % | of it at the window % | freezes ≥100 ms /min | rollbacks/s | mean depth | max depth | late inputs/s | resyncs | delay | window | measured RTT/jitter ms |"
    );
    for (rtt, jitter, retx) in [
        (4, 1, 0),
        (50, 5, 1),
        (150, 15, 1),
        (300, 30, 1),
        (300, 30, 0),
    ] {
        let mut sim = Sim::new(&ARENA8, RoomDefaults::default(), 0x1A7 + rtt);
        for i in 0..PEERS {
            sim.connect(i as u8, Net::tcp(rtt, jitter, retx), busy_input);
        }
        sim.run_ms(4_000); // settle
        let s0: Vec<_> = (0..PEERS).map(|i| *sim.peers[i].client.stats()).collect();
        let steps0 = sim.steps.len();
        // A freeze: the shown (predicted) tick did not move for over two tick intervals.
        let mut last = [(0u32, 0u64); PEERS];
        let (mut frozen_ms, mut freezes, mut at_window_ms) = (0u64, 0u32, 0u64);
        for ms in 0..SECS * 1_000 {
            sim.tick_ms();
            for (i, l) in last.iter_mut().enumerate() {
                let t = sim.peers[i].client.predicted_tick();
                if t != l.0 || ms == 0 {
                    *l = (t, ms);
                } else if ms - l.1 > 33 {
                    frozen_ms += 1;
                    let c = &sim.peers[i].client;
                    if c.predicted_tick() - c.confirmed_tick() >= c.stats().window {
                        at_window_ms += 1;
                    }
                    if ms - l.1 == 100 {
                        freezes += 1;
                    }
                }
            }
        }
        let late: u32 = sim.steps[steps0..]
            .iter()
            .map(|s| u32::from(s.inputs_late))
            .sum();
        let (mut rb, mut rbt, mut deepest, mut resyncs) = (0, 0, 0, 0);
        for (i, s0) in s0.iter().enumerate() {
            let s = sim.peers[i].client.stats();
            rb += s.rollbacks - s0.rollbacks;
            rbt += s.rollback_ticks - s0.rollback_ticks;
            deepest = deepest.max(s.max_depth);
            resyncs += s.resyncs;
        }
        let s = sim.peers[0].client.stats();
        let n = (PEERS as u64 * SECS) as f64;
        eprintln!(
            "| {rtt} | {jitter} | {retx} | {:.2} | {:.0} | {:.1} | {:.1} | {:.1} | {deepest} | {:.2} | {resyncs} | {} | {} | {:.0}/{:.1} |",
            frozen_ms as f64 / (n * 10.0),
            at_window_ms as f64 * 100.0 / frozen_ms.max(1) as f64,
            f64::from(freezes) * 60.0 / n,
            f64::from(rb) / n,
            f64::from(rbt) / f64::from(rb.max(1)),
            f64::from(late) / n,
            s.input_delay,
            s.window,
            f64::from(s.rtt_us) / 1e3,
            f64::from(s.jitter_us) / 1e3,
        );
        assert_clean(&sim);
    }
}
