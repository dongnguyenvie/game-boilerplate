//! T4 (server.md §10): a real shard thread with real rooms and in-memory outboxes: deadline
//! order and phase stagger, catch-up ≤ 3 then the epoch shift (`ticks_dropped`), `catch_unwind`
//! isolating one room, effects retried when the effect queue is full, the metrics ping-pong,
//! and a loop that neither allocates nor frees (D1).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use rb_game_room::{
    JoinRequest, ModeSpec, Outbox, OutboxError, Room, RoomConfig, RoomDefaults, RoomEffect,
};
use rb_game_shard::{
    Effect, MetricsPipe, ShardConfig, ShardCtl, ShardMetrics, TickClock, build_shard, spawn_shard,
};
use rb_sim_netcode::{
    Inbound, MatchId, MsgTag, NetMode, RelayReader, SessionId, TickTimeline, peek_tag,
};
use rb_sim_world::WorldConfig;

static ARENA8: ModeSpec = ModeSpec {
    id: 1,
    name: "arena8",
    net: NetMode::Relay,
    world: WorldConfig {
        seed: 0,
        tick_hz: 60,
        deco_count: 0,
        projectile_cap: rb_sim_contract::PROJECTILE_CAP,
        bot_mask: 0,
        connected_mask: 0,
    },
    slots: 8,
    match_ticks: 60 * 60 * 5,
    byte_budget: 0,
    view_radius_cells: 0,
    open: false,
};

/// A writer: (clock µs, newest relay tick) per relay frame; the frame itself is dropped at once,
/// as a socket writer would.
#[derive(Clone)]
struct Probe {
    clock: TickClock,
    room: u8,
    log: Arc<Mutex<Vec<(u64, u8, u32)>>>,
    /// Panic in `try_send` once set (a bug in a room's publish path).
    panic: Arc<AtomicBool>,
}

impl Outbox for Probe {
    fn try_send(&mut self, frame: Bytes) -> Result<(), OutboxError> {
        assert!(
            !self.panic.load(Ordering::Relaxed),
            "injected panic in room {}",
            self.room
        );
        if peek_tag(&frame) == Ok(MsgTag::Relay)
            && let Ok((h, _)) = RelayReader::new(&frame)
        {
            self.log
                .lock()
                .unwrap()
                .push((self.clock.now_us(), self.room, h.newest_tick));
        }
        Ok(())
    }
}

/// An outbox that never allocates: a bounded channel drained by a writer thread.
struct ChanOutbox(Sender<Bytes>);

impl Outbox for ChanOutbox {
    fn try_send(&mut self, frame: Bytes) -> Result<(), OutboxError> {
        match self.0.try_send(frame) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(OutboxError::Full),
            Err(TrySendError::Disconnected(_)) => Err(OutboxError::Closed),
        }
    }
}

struct Rig {
    clock: TickClock,
    effects: Receiver<Effect>,
    full_rx: Receiver<Box<ShardMetrics>>,
    empty_tx: Sender<Box<ShardMetrics>>,
    /// Kept so the rooms' input rings stay connected.
    producers: Vec<rtrb::Producer<Inbound>>,
}

impl Rig {
    fn new(effect_cap: usize) -> (Self, Sender<Effect>, MetricsPipe) {
        let clock = TickClock::new(Instant::now() - Duration::from_secs(10));
        let (etx, erx) = bounded(effect_cap);
        let (full_tx, full_rx) = bounded(2);
        let (empty_tx, empty_rx) = bounded(2);
        for i in 0..2 {
            empty_tx.send(Box::new(ShardMetrics::new(i))).unwrap();
        }
        let rig = Self {
            clock,
            effects: erx,
            full_rx,
            empty_tx,
            producers: Vec::new(),
        };
        (rig, etx, MetricsPipe { full_tx, empty_rx })
    }

    /// A room whose tick 1 is due at `epoch_us`, with one player on `outbox`.
    fn room(&mut self, id: u8, epoch_us: u64, outbox: Box<dyn Outbox>) -> Box<Room> {
        let d = RoomDefaults::default();
        let cfg = RoomConfig::new(MatchId([id; 16]), &ARENA8, u64::from(id), [None; 8], &d);
        let tl = Arc::new(TickTimeline::new(epoch_us, 60));
        let mut room = Box::new(Room::new(cfg, tl).unwrap());
        let (tx, rx) = rtrb::RingBuffer::new(256);
        self.producers.push(tx);
        let join = room.join(JoinRequest {
            slot: 0,
            session: SessionId(u64::from(id)),
            user_id: [id; 16],
            resume_tick: None,
            input: rx,
            outbox,
        });
        assert!(join.is_ok());
        room
    }

    fn probe(&self, room: u8, log: &Arc<Mutex<Vec<(u64, u8, u32)>>>) -> (Probe, Arc<AtomicBool>) {
        let panic = Arc::new(AtomicBool::new(false));
        let p = Probe {
            clock: self.clock,
            room,
            log: log.clone(),
            panic: panic.clone(),
        };
        (p, panic)
    }

    /// Takes the metric sets the shard sent (and sends each back cleared).
    fn metrics(&self) -> Vec<rb_game_shard::Counters> {
        let mut out = Vec::new();
        while let Ok(mut m) = self.full_rx.try_recv() {
            out.push(m.c);
            m.reset();
            let _ = self.empty_tx.try_send(m);
        }
        out
    }

    fn drain_effects(&self) -> Vec<Effect> {
        self.effects.try_iter().collect()
    }
}

fn cfg(max_rooms: u16) -> ShardConfig {
    ShardConfig {
        max_rooms,
        metrics_period_ms: 200,
        ..ShardConfig::new(0)
    }
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[test]
fn rooms_tick_on_their_deadlines_in_phase_order() {
    let (mut rig, etx, pipe) = Rig::new(1024);
    let log = Arc::new(Mutex::new(Vec::new()));
    let start = rig.clock.now_us() + 50_000;
    // Four rooms staggered by a quarter tick.
    let mut rooms = Vec::new();
    for r in 0..4u8 {
        let (p, _) = rig.probe(r, &log);
        rooms.push(rig.room(r + 1, start + u64::from(r) * 16_667 / 4, Box::new(p)));
    }
    let h = spawn_shard(cfg(8), rig.clock, etx, pipe).unwrap();
    for room in rooms {
        h.ctl.send(ShardCtl::Adopt(room)).unwrap();
    }
    let mut m = 0u64;
    for _ in 0..11 {
        sleep_ms(100);
        m += rig.metrics().iter().map(|c| c.ticks).sum::<u64>();
    }
    h.ctl.send(ShardCtl::Shutdown).unwrap();
    let stopped = rig.clock.now_us();
    h.thread.join().unwrap();
    m += rig.metrics().iter().map(|c| c.ticks).sum::<u64>();

    let log = log.lock().unwrap().clone();
    // Each room's tick k goes out at its deadline (≤ 2 ms late on an idle machine; 5 ms bound).
    let mut late = Vec::new();
    for &(at, r, tick) in &log {
        let deadline = start + u64::from(r) * 16_667 / 4 + u64::from(tick) * 1_000_000 / 60;
        assert!(
            at + 200 >= deadline,
            "room {r} tick {tick} sent {} µs early",
            deadline - at
        );
        late.push(at.saturating_sub(deadline));
    }
    late.sort_unstable();
    let p99 = late[late.len() * 99 / 100];
    eprintln!(
        "deadline lateness: p50 {} µs, p99 {} µs, max {} µs over {} frames",
        late[late.len() / 2],
        p99,
        late[late.len() - 1],
        late.len()
    );
    assert!(p99 < 5_000, "p99 lateness {p99} µs");
    // Phase order: the rooms take turns 0, 1, 2, 3, 0, …
    let order: Vec<u8> = log.iter().map(|e| e.1).collect();
    let turns = order.windows(2).filter(|w| w[1] == (w[0] + 1) % 4).count();
    assert!(
        turns * 100 >= (order.len() - 1) * 95,
        "{turns} of {} in phase order",
        order.len() - 1
    );
    // The window is 11 sleeps of 100 ms, longer on a loaded machine: count against its real length.
    let window = stopped.saturating_sub(start);
    let due = (window * 60 / 1_000_000) as usize;
    for r in 0..4 {
        let n = log.iter().filter(|e| e.1 == r).count();
        assert!(
            (55..=due + 2).contains(&n),
            "room {r}: {n} ticks in {window} µs ({due} due)"
        );
    }
    assert!(m > 200, "{m} ticks counted");
}

#[test]
fn a_room_far_behind_catches_up_three_ticks_then_shifts() {
    let (mut rig, etx, pipe) = Rig::new(1024);
    let log = Arc::new(Mutex::new(Vec::new()));
    let (p, _) = rig.probe(0, &log);
    let now = rig.clock.now_us();
    // Tick 1 was due 1 s ago: 60 ticks behind.
    let room = rig.room(1, now - 1_000_000, Box::new(p));
    let h = spawn_shard(cfg(8), rig.clock, etx, pipe).unwrap();
    h.ctl.send(ShardCtl::Adopt(room)).unwrap();
    let mut c = Vec::new();
    for _ in 0..5 {
        sleep_ms(100);
        c.extend(rig.metrics());
    }
    h.ctl.send(ShardCtl::Shutdown).unwrap();
    h.thread.join().unwrap();
    c.extend(rig.metrics());
    let dropped: u64 = c.iter().map(|c| c.ticks_dropped).sum();
    let ticks: u64 = c.iter().map(|c| c.ticks).sum();
    eprintln!("catch-up: ticks {ticks}, dropped {dropped}");
    assert!((55..=62).contains(&dropped), "dropped {dropped}");
    // 3 catch-up ticks, then ~30 in 0.5 s, no further burst.
    assert!((30..=36).contains(&ticks), "ticks {ticks}");
    let log = log.lock().unwrap();
    // The first publish runs up to 3 ticks back to back; the relay frames carry them in order.
    assert!(log.windows(2).all(|w| w[1].2 > w[0].2));
}

#[test]
fn a_panicking_room_is_isolated() {
    let (mut rig, etx, pipe) = Rig::new(1024);
    let log = Arc::new(Mutex::new(Vec::new()));
    let start = rig.clock.now_us() + 20_000;
    let (pa, panic_a) = rig.probe(0, &log);
    let (pb, _) = rig.probe(1, &log);
    let a = rig.room(1, start, Box::new(pa));
    let b = rig.room(2, start + 8_000, Box::new(pb));
    let h = spawn_shard(cfg(8), rig.clock, etx, pipe).unwrap();
    h.ctl.send(ShardCtl::Adopt(a)).unwrap();
    h.ctl.send(ShardCtl::Adopt(b)).unwrap();
    sleep_ms(300);
    panic_a.store(true, Ordering::Relaxed);
    sleep_ms(500);
    assert_eq!(h.rooms.load(Ordering::Relaxed), 1);
    h.ctl.send(ShardCtl::Shutdown).unwrap();
    h.thread.join().unwrap();

    let effects = rig.drain_effects();
    let failed: Vec<_> = effects
        .iter()
        .filter_map(|e| match e {
            Effect::RoomFailed {
                match_id,
                tick,
                panic,
                ..
            } => Some((*match_id, *tick, panic.downcast_ref::<String>().cloned())),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, MatchId([1; 16]));
    assert!(
        failed[0]
            .2
            .as_deref()
            .unwrap_or("")
            .contains("injected panic"),
        "{:?}",
        failed[0].2
    );
    // The failed room's session came back to the side runtime.
    assert!(effects.iter().any(|e| matches!(e, Effect::DropSession(_))));
    let log = log.lock().unwrap();
    let after = log
        .iter()
        .filter(|e| e.1 == 1 && e.0 > start + 310_000)
        .count();
    assert!(after > 25, "room b ticked {after} times after a panicked");
    let panics: u64 = rig.metrics().iter().map(|c| c.panics).sum();
    assert_eq!(panics, 1);
}

#[test]
fn effects_wait_in_the_retry_array_while_the_queue_is_full() {
    let (mut rig, etx, pipe) = Rig::new(2);
    let log = Arc::new(Mutex::new(Vec::new()));
    let start = rig.clock.now_us() + 20_000;
    let h = spawn_shard(cfg(16), rig.clock, etx, pipe).unwrap();
    for r in 0..12u8 {
        let (p, _) = rig.probe(r, &log);
        let room = rig.room(r + 1, start, Box::new(p));
        h.ctl.send(ShardCtl::Adopt(room)).unwrap();
    }
    // Nobody reads for 0.3 s: 12 RoomStarted + room effects (Started, PlayerConnected) back up.
    sleep_ms(300);
    let mut got = Vec::new();
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until {
        if let Ok(e) = rig.effects.recv_timeout(Duration::from_millis(20)) {
            got.push(e);
        }
    }
    h.ctl.send(ShardCtl::Shutdown).unwrap();
    let started = got
        .iter()
        .filter(|e| matches!(e, Effect::RoomStarted { .. }))
        .count();
    let connected = got
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Room {
                    effect: RoomEffect::PlayerConnected(0),
                    ..
                }
            )
        })
        .count();
    assert_eq!((started, connected), (12, 12));
    drop(got);
    while rig.effects.recv_timeout(Duration::from_millis(500)).is_ok() {}
    h.thread.join().unwrap();
}

#[test]
fn metric_sets_ping_pong_and_count_ticks() {
    let (mut rig, etx, pipe) = Rig::new(1024);
    let log = Arc::new(Mutex::new(Vec::new()));
    let (p, _) = rig.probe(0, &log);
    let room = rig.room(1, rig.clock.now_us() + 10_000, Box::new(p));
    let h = spawn_shard(cfg(8), rig.clock, etx, pipe).unwrap();
    h.ctl.send(ShardCtl::Adopt(room)).unwrap();
    let mut sets = Vec::new();
    for _ in 0..5 {
        sleep_ms(220);
        sets.extend(rig.metrics());
    }
    h.ctl.send(ShardCtl::Shutdown).unwrap();
    h.thread.join().unwrap();
    sets.extend(rig.metrics());
    assert!(sets.len() >= 5, "{} sets", sets.len());
    // Each set counts its own period (≈ 12 ticks per 200 ms), not a running total.
    let mid = &sets[1..sets.len() - 1];
    assert!(
        mid.iter().all(|c| (8..=16).contains(&c.ticks)),
        "{:?}",
        mid.iter().map(|c| c.ticks).collect::<Vec<_>>()
    );
    assert!(mid.iter().all(|c| c.rooms == 1 && c.players == 1));
}

#[test]
fn drain_refuses_new_rooms_and_exits_when_empty() {
    let (mut rig, etx, pipe) = Rig::new(1024);
    let log = Arc::new(Mutex::new(Vec::new()));
    let h = spawn_shard(cfg(8), rig.clock, etx, pipe).unwrap();
    h.ctl.send(ShardCtl::Drain).unwrap();
    let (p, _) = rig.probe(0, &log);
    let room = rig.room(1, rig.clock.now_us(), Box::new(p));
    // An empty draining shard may exit before the Adopt arrives: the send then hands the room back.
    let refused_by_exit = h.ctl.send(ShardCtl::Adopt(room)).is_err();
    h.thread.join().unwrap();
    let e = rig.drain_effects();
    assert!(
        refused_by_exit || matches!(e[0], Effect::RoomClosed { .. }),
        "the room came back unadopted"
    );
    assert!(matches!(e.last(), Some(Effect::Stopped { shard: 0 })));
}

/// One shard loop run with eight rooms for `ms`, counted on the shard thread.
fn loop_allocs(ms: u64) -> (allocation_counter::AllocationInfo, u64) {
    let (mut rig, etx, pipe) = Rig::new(1024);
    let start = rig.clock.now_us() + 20_000;
    let mut rooms = Vec::new();
    let mut writers = Vec::new();
    for r in 0..8u8 {
        let (tx, rx) = bounded::<Bytes>(256);
        writers.push(std::thread::spawn(move || rx.iter().count()));
        rooms.push(rig.room(
            r + 1,
            start + u64::from(r) * 2_000,
            Box::new(ChanOutbox(tx)),
        ));
    }
    let (shard, ctl, gauge) = build_shard(cfg(16), rig.clock, etx, pipe);
    let t = std::thread::spawn(move || allocation_counter::measure(|| shard.run()));
    for room in rooms {
        ctl.send(ShardCtl::Adopt(room)).unwrap();
    }
    let effects = rig.effects.clone();
    let reader = std::thread::spawn(move || {
        let mut n = 0;
        while let Ok(e) = effects.recv_timeout(Duration::from_secs(30)) {
            n += 1;
            if matches!(e, Effect::Stopped { .. }) {
                break;
            }
            drop(e); // rooms and sessions are freed here, on the side runtime
        }
        n
    });
    let mut ticks = 0;
    for _ in 0..ms / 100 {
        sleep_ms(100);
        ticks += rig.metrics().iter().map(|c| c.ticks).sum::<u64>();
    }
    assert_eq!(gauge.load(Ordering::Relaxed), 8);
    ctl.send(ShardCtl::Shutdown).unwrap();
    let info = t.join().unwrap();
    assert!(reader.join().unwrap() >= 8 * 3);
    drop(rig.producers);
    let frames: usize = writers.into_iter().map(|w| w.join().unwrap()).sum();
    assert!(frames > 8 * 50);
    (info, ticks)
}

/// D1: the loop (adopt, step, publish, effects, metric swaps, shutdown) does not allocate per
/// tick. What the shard thread does allocate is a fixed set on its first channel wait
/// (crossbeam's thread-local context and waker entry, ≈ 10 small blocks), the same for a 1 s and
/// a 3 s run; what it frees is its own state when the thread exits.
#[test]
fn the_shard_loop_does_not_allocate_per_tick() {
    let (short, t1) = loop_allocs(1_000);
    let (long, t3) = loop_allocs(3_000);
    eprintln!("shard loop 1 s ({t1} ticks): {short:?}");
    eprintln!("shard loop 3 s ({t3} ticks): {long:?}");
    assert!(t3 > 2 * t1);
    assert_eq!(
        short.count_total, long.count_total,
        "allocations grow with run time"
    );
    assert_eq!(short.bytes_total, long.bytes_total);
    assert!(
        long.count_total <= 24 && long.bytes_total <= 2_048,
        "{long:?}"
    );
}
