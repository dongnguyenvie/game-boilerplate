//! A simulated network between real `ClientSession`s and one `Room` (server.md §10 T3/T8):
//! a µs clock, a latency/jitter/loss lane per direction, in-memory outboxes the test can fill
//! or close, and the host's part of the session (Ping → Pong, decode into `Inbound`).
#![allow(dead_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use rb_game_room::{
    JoinRequest, ModeSpec, Outbox, OutboxError, PublishReport, Room, RoomConfig, RoomDefaults,
    RoomEffect, SessionId, StepReport,
};
use rb_sim_netcode::client::{ClientConfig, ClientSession};
use rb_sim_netcode::{
    DecodeError, Hello, Inbound, InputFrame, MatchId, MsgTag, NetMode, Pong, ResyncRequest,
    TickTimeline, WIRE_FINGERPRINT, decode_control, decode_input, peek_tag,
};
use rb_sim_world::WorldConfig;

const fn world(tick_hz: u32) -> WorldConfig {
    WorldConfig {
        seed: 0,
        tick_hz,
        deco_count: 0,
        projectile_cap: rb_sim_contract::PROJECTILE_CAP,
        bot_mask: 0,
        connected_mask: 0,
    }
}

/// The modes of `rb_game_app::modes` (ids match `online_world`, which the client uses).
pub static ARENA8: ModeSpec = ModeSpec {
    id: 1,
    name: "arena8",
    net: NetMode::Relay,
    world: world(60),
    slots: 8,
    match_ticks: 60 * 60 * 5,
    byte_budget: 0,
    view_radius_cells: 0,
    open: false,
};
pub static SYNC8: ModeSpec = ModeSpec {
    id: 3,
    name: "arena8-sync",
    net: NetMode::StateSync,
    world: world(30),
    slots: 8,
    match_ticks: 30 * 60 * 5,
    byte_budget: 600,
    view_radius_cells: 24,
    open: false,
};
/// arena8-sync with a 5 s match.
pub static SHORT_SYNC: ModeSpec = ModeSpec {
    match_ticks: 150,
    ..SYNC8
};
/// The drop-in room (docs/specs/open-room.md), like `rb_game_app::modes` id 4.
pub static OPEN: ModeSpec = ModeSpec {
    id: 4,
    name: "open",
    match_ticks: 60 * 60 * 30,
    open: true,
    ..ARENA8
};
/// arena8 with a 5 s match.
pub static SHORT: ModeSpec = ModeSpec {
    match_ticks: 300,
    ..ARENA8
};

// ---- Deterministic randomness -------------------------------------------------------------------

#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
}

// ---- Outbox -------------------------------------------------------------------------------------

#[derive(Default)]
pub struct OutState {
    pub q: VecDeque<Bytes>,
    pub cap: usize,
    /// The test holds the queue full (a slow reader).
    pub full: bool,
    pub closed: bool,
}

#[derive(Clone)]
pub struct SimOutbox(pub Arc<Mutex<OutState>>);

impl SimOutbox {
    pub fn new(cap: usize) -> Self {
        Self(Arc::new(Mutex::new(OutState {
            q: VecDeque::with_capacity(cap),
            cap,
            full: false,
            closed: false,
        })))
    }
    pub fn set_full(&self, full: bool) {
        self.0.lock().unwrap().full = full;
    }
    pub fn close(&self) {
        self.0.lock().unwrap().closed = true;
    }
    pub fn drain(&self) -> Vec<Bytes> {
        self.0.lock().unwrap().q.drain(..).collect()
    }
    pub fn set_cap(&self, cap: usize) {
        self.0.lock().unwrap().cap = cap;
    }
    /// The oldest frame (a writer that sends one frame).
    pub fn pop(&self) -> Option<Bytes> {
        self.0.lock().unwrap().q.pop_front()
    }
}

impl Outbox for SimOutbox {
    fn try_send(&mut self, frame: Bytes) -> Result<(), OutboxError> {
        let mut s = self.0.lock().unwrap();
        if s.closed {
            return Err(OutboxError::Closed);
        }
        if s.full || s.q.len() >= s.cap {
            return Err(OutboxError::Full);
        }
        s.q.push_back(frame);
        Ok(())
    }
}

// ---- Network lanes ------------------------------------------------------------------------------

/// One direction of a link. WebSocket is ordered and reliable, so a message is never delivered
/// before the one sent ahead of it; `loss_pct` drops client inputs only (a test of redundancy).
/// `retx_pct` is TCP's loss: the message is resent about one RTT (+ 20 ms) later and holds the
/// ones behind it (head-of-line).
#[derive(Clone, Copy, Debug, Default)]
pub struct Net {
    pub latency_us: u64,
    pub jitter_us: u64,
    pub loss_pct: u64,
    pub retx_pct: u64,
}

impl Net {
    pub const LAN: Net = Net {
        latency_us: 1_000,
        jitter_us: 0,
        loss_pct: 0,
        retx_pct: 0,
    };
    pub fn wan(latency_ms: u64, jitter_ms: u64, loss_pct: u64) -> Net {
        Net {
            latency_us: latency_ms * 1000,
            jitter_us: jitter_ms * 1000,
            loss_pct,
            retx_pct: 0,
        }
    }

    /// A TCP path: `rtt_ms` round trip, up to `jitter_ms` more each way, `retx_pct` % of the
    /// messages each way resent (delayed by about an RTT, in order).
    pub fn tcp(rtt_ms: u64, jitter_ms: u64, retx_pct: u64) -> Net {
        Net {
            latency_us: rtt_ms * 500,
            jitter_us: jitter_ms * 1000,
            loss_pct: 0,
            retx_pct,
        }
    }
}

#[derive(Default)]
pub struct Lane {
    q: VecDeque<(u64, Bytes)>,
    last_at: u64,
}

impl Lane {
    fn send(&mut self, now: u64, net: Net, rng: &mut Rng, msg: Bytes) {
        let mut at = now + net.latency_us + rng.below(net.jitter_us + 1);
        if net.retx_pct > 0 && rng.below(100) < net.retx_pct {
            at += 2 * net.latency_us + 20_000;
        }
        let at = at.max(self.last_at);
        self.last_at = at;
        self.q.push_back((at, msg));
    }
    fn due(&mut self, now: u64) -> Option<Bytes> {
        if self.q.front().is_some_and(|(at, _)| *at <= now) {
            self.q.pop_front().map(|(_, m)| m)
        } else {
            None
        }
    }
}

// ---- Peers and the simulation -------------------------------------------------------------------

pub type InputFn = fn(slot: u8, tick: u32) -> InputFrame;

/// Moves, turns and fires on a slot-dependent pattern.
pub fn busy_input(slot: u8, tick: u32) -> InputFrame {
    let s = u32::from(slot);
    let dir = |k: u32| (((tick / 25 + s * 7 + k) % 3) as i16 - 1) * 32767;
    InputFrame {
        buttons: u16::from((tick / 6 + s).is_multiple_of(4)),
        move_x: dir(0),
        move_y: dir(1),
        aim: (tick * 300 + s * 8000) as u16,
    }
}

pub struct Peer {
    pub slot: u8,
    pub client: ClientSession,
    pub session: SessionId,
    pub tx: Option<rtrb::Producer<Inbound>>,
    pub outbox: SimOutbox,
    pub up: Lane,
    pub down: Lane,
    pub up_net: Net,
    pub down_net: Net,
    pub rng: Rng,
    pub input: InputFn,
    /// Every server message this peer received, in order.
    pub log: Vec<Bytes>,
    pub decode_errors: Vec<DecodeError>,
    /// Inputs lost on the up lane.
    pub lost: u32,
    /// Peers with `run: false` have no client: the test reads `outbox` itself.
    pub run: bool,
    /// The client's clock runs this many µs per second fast (negative: slow) (T8).
    pub drift_ppm: i64,
    /// Server messages wait in the down lane while set (T8: the client must stall).
    pub hold_down: bool,
    /// Everything the client was given and did, when set (T9 records it for the wasm replay).
    pub trace: Option<Vec<TraceEvent>>,
}

/// One client call: the times are the client's clock, µs.
pub enum TraceEvent {
    Message(u64, Bytes),
    /// `advance(now, input)`, then the ticks stepped, the predicted tick and its world hash.
    Advance(u64, InputFrame, u32, u32, u64),
}

impl Peer {
    /// The client's clock at sim time `now`.
    pub fn clock(&self, now: u64) -> u64 {
        (now as i64 + now as i64 * self.drift_ppm / 1_000_000) as u64
    }
}

pub struct Sim {
    pub room: Room,
    pub timeline: Arc<TickTimeline>,
    pub now: u64,
    pub peers: Vec<Peer>,
    pub steps: Vec<StepReport>,
    pub pubs: Vec<PublishReport>,
    pub effects: Vec<RoomEffect>,
    pub dt_us: u64,
    /// Sim time per `tick_ms` call, µs (default 1 000; T8 runs finer).
    pub step_us: u64,
    /// Count allocations inside `step` + `publish` (the room's §7 rule).
    pub count_allocs: bool,
    pub room_allocs: u64,
    /// (tick, allocations) of every counted step + publish that allocated.
    pub alloc_ticks: Vec<(u32, u64)>,
    /// Wall time of each `step` and `publish`, ns (B2); filled when `time_room`.
    pub time_room: bool,
    pub step_ns: Vec<u64>,
    pub publish_ns: Vec<u64>,
    next_session: u64,
    seed: u64,
}

pub const OUTBOX_CAP: usize = 256;
pub const RING: usize = 256;

impl Sim {
    pub fn new(mode: &'static ModeSpec, defaults: RoomDefaults, seed: u64) -> Sim {
        Sim::with_bots(mode, defaults, seed, 0)
    }

    /// A room whose `bots` slots are bots from tick 0 (D11).
    pub fn with_bots(mode: &'static ModeSpec, defaults: RoomDefaults, seed: u64, bots: u8) -> Sim {
        let timeline = Arc::new(TickTimeline::new(0, mode.world.tick_hz as u16));
        let cfg =
            RoomConfig::new(MatchId([7; 16]), mode, seed, [None; 8], &defaults).with_bots(bots);
        let room = Room::new(cfg, timeline.clone()).unwrap();
        Sim {
            room,
            timeline,
            now: 0,
            peers: Vec::new(),
            steps: Vec::new(),
            pubs: Vec::new(),
            effects: Vec::new(),
            dt_us: 1_000_000 / u64::from(mode.world.tick_hz),
            step_us: 1_000,
            count_allocs: false,
            room_allocs: 0,
            alloc_ticks: Vec::new(),
            time_room: false,
            step_ns: Vec::new(),
            publish_ns: Vec::new(),
            next_session: 1,
            seed,
        }
    }

    fn endpoints(
        &mut self,
        slot: u8,
        resume_tick: Option<u32>,
    ) -> (SessionId, rtrb::Producer<Inbound>, SimOutbox) {
        let (tx, rx) = rtrb::RingBuffer::new(RING);
        let outbox = SimOutbox::new(OUTBOX_CAP);
        let session = SessionId(self.next_session);
        self.next_session += 1;
        let req = JoinRequest {
            slot,
            session,
            user_id: [slot + 1; 16],
            resume_tick,
            input: rx,
            outbox: Box::new(outbox.clone()),
        };
        assert!(self.room.join(req).is_ok(), "join slot {slot}");
        (session, tx, outbox)
    }

    /// A client in `slot` (the host's admission is skipped: the Hello is read, not verified).
    pub fn connect(&mut self, slot: u8, net: Net, input: InputFn) -> usize {
        let mut client = ClientSession::new(ClientConfig::default());
        client.hello(b"ticket", WIRE_FINGERPRINT, self.now);
        client.clear_outgoing();
        let (session, tx, outbox) = self.endpoints(slot, None);
        self.peers.push(Peer {
            slot,
            client,
            session,
            tx: Some(tx),
            outbox,
            up: Lane::default(),
            down: Lane::default(),
            up_net: net,
            down_net: net,
            rng: Rng::new(self.seed ^ u64::from(slot) << 32),
            input,
            log: Vec::new(),
            decode_errors: Vec::new(),
            lost: 0,
            run: true,
            drift_ppm: 0,
            hold_down: false,
            trace: None,
        });
        self.peers.len() - 1
    }

    /// A slot with endpoints but no client: the test reads the outbox and pushes inputs itself.
    pub fn raw(&mut self, slot: u8) -> usize {
        let (session, tx, outbox) = self.endpoints(slot, None);
        self.peers.push(Peer {
            slot,
            client: ClientSession::new(ClientConfig::default()),
            session,
            tx: Some(tx),
            outbox,
            up: Lane::default(),
            down: Lane::default(),
            up_net: Net::LAN,
            down_net: Net::LAN,
            rng: Rng::new(1),
            input: busy_input,
            log: Vec::new(),
            decode_errors: Vec::new(),
            lost: 0,
            run: false,
            drift_ppm: 0,
            hold_down: false,
            trace: None,
        });
        self.peers.len() - 1
    }

    /// The transport closes (the room sees the abandoned ring at its next step); frames in
    /// flight are lost.
    pub fn drop_link(&mut self, i: usize) {
        let p = &mut self.peers[i];
        p.tx = None;
        p.outbox.close();
        p.up = Lane::default();
        p.down = Lane::default();
    }

    /// A new socket for the same client: `Hello` (with its `resume_tick`), then a new join.
    pub fn reconnect(&mut self, i: usize) -> Option<u32> {
        let now = self.now;
        let p = &mut self.peers[i];
        let now = p.clock(now);
        p.client.hello(b"ticket", WIRE_FINGERPRINT, now);
        let out = p.client.outgoing().to_vec();
        p.client.clear_outgoing();
        let len = usize::from(u16::from_le_bytes([out[0], out[1]]));
        let hello: Hello<'_> = decode_control(&out[2..2 + len]).unwrap();
        let resume = hello.resume_tick;
        let slot = p.slot;
        let (session, tx, outbox) = self.endpoints(slot, resume);
        let p = &mut self.peers[i];
        p.session = session;
        p.tx = Some(tx);
        p.outbox = outbox;
        p.up = Lane::default();
        p.down = Lane::default();
        resume
    }

    /// One millisecond.
    pub fn tick_ms(&mut self) {
        self.now += self.step_us;
        let now = self.now;
        // Client → server.
        for p in self.peers.iter_mut().filter(|p| p.run) {
            while let Some(m) = p.up.due(now) {
                let Some(tx) = p.tx.as_mut() else { break };
                match peek_tag(&m) {
                    Ok(MsgTag::Input) => {
                        if let Ok(pk) = decode_input(&m, now) {
                            let _ = tx.push(Inbound::Input(pk));
                        }
                    }
                    Ok(MsgTag::Ping) => {
                        let ping: rb_sim_netcode::Ping = decode_control(&m).unwrap();
                        let pong = Pong {
                            client_us: ping.client_us,
                            server_tick_q8: self.timeline.tick_q8_at(now),
                        };
                        let mut buf = [0u8; 32];
                        let n = rb_sim_netcode::encode_control(&pong, &mut buf).unwrap();
                        let net = p.down_net;
                        p.down
                            .send(now, net, &mut p.rng, Bytes::copy_from_slice(&buf[..n]));
                    }
                    Ok(MsgTag::ResyncRequest) => {
                        let r: ResyncRequest = decode_control(&m).unwrap();
                        let _ = tx.push(Inbound::Resync(r));
                    }
                    Ok(MsgTag::Leave) => {
                        let _ = tx.push(Inbound::Leave);
                    }
                    other => panic!("client sent {other:?}"),
                }
            }
        }
        // The room.
        while self.room.next_deadline_us() <= now {
            let room = &mut self.room;
            let mut rep = None;
            let (mut step_ns, mut publish_ns) = (0, 0);
            // Wall time for B2 only: it never reaches the room or a client.
            #[allow(clippy::disallowed_methods)]
            let info = allocation_counter::measure(|| {
                let t0 = std::time::Instant::now();
                let s = room.step(now);
                let t1 = std::time::Instant::now();
                let p = room.publish();
                step_ns = (t1 - t0).as_nanos() as u64;
                publish_ns = t1.elapsed().as_nanos() as u64;
                rep = Some((s, p));
            });
            if self.time_room {
                self.step_ns.push(step_ns);
                self.publish_ns.push(publish_ns);
            }
            if self.count_allocs {
                self.room_allocs += info.count_total;
                if info.count_total > 0 {
                    self.alloc_ticks.push((self.room.tick(), info.count_total));
                }
            }
            let (s, p) = rep.unwrap();
            self.steps.push(s);
            self.pubs.push(p);
            while let Some(e) = self.room.peek_effect() {
                self.effects.push(*e);
                self.room.effect_sent();
            }
            while self.room.retired().is_some() {}
        }
        // Server → client, and the client's tick.
        for p in self.peers.iter_mut().filter(|p| p.run) {
            if p.tx.is_some() {
                let frames = p.outbox.drain();
                for f in frames {
                    let net = p.down_net;
                    // A writer copies the frame into the socket and drops it, so the room's
                    // arena gets its space back; the network delay applies to the copy.
                    let f = Bytes::copy_from_slice(&f);
                    p.down.send(now, net, &mut p.rng, f);
                }
            }
            let cnow = p.clock(now);
            while let Some(m) = (!p.hold_down).then(|| p.down.due(now)).flatten() {
                if let Err(e) = p.client.on_message(&m, cnow) {
                    p.decode_errors.push(e);
                }
                if let Some(t) = p.trace.as_mut() {
                    t.push(TraceEvent::Message(cnow, m.clone()));
                }
                p.log.push(m);
            }
            let tick = p.client.predicted_tick() + 1;
            let input = (p.input)(p.slot, tick);
            let stepped = p.client.advance(cnow, input);
            if let Some(t) = p.trace.as_mut() {
                let hash = p.client.world().map_or(0, |w| w.state_hash());
                t.push(TraceEvent::Advance(
                    cnow,
                    input,
                    stepped,
                    p.client.predicted_tick(),
                    hash,
                ));
            }
            let out = p.client.outgoing().to_vec();
            p.client.clear_outgoing();
            let mut at = 0;
            while at + 2 <= out.len() {
                let len = usize::from(u16::from_le_bytes([out[at], out[at + 1]]));
                let msg = Bytes::copy_from_slice(&out[at + 2..at + 2 + len]);
                at += 2 + len;
                if msg[0] == MsgTag::Input as u8 && p.rng.below(100) < p.up_net.loss_pct {
                    p.lost += 1;
                    continue;
                }
                let net = p.up_net;
                p.up.send(now, net, &mut p.rng, msg);
            }
        }
    }

    pub fn run_ms(&mut self, ms: u64) {
        for _ in 0..ms * 1_000 / self.step_us {
            self.tick_ms();
        }
    }

    /// Runs until the room has stepped `tick`.
    pub fn run_to_tick(&mut self, tick: u32) {
        while self.room.tick() < tick {
            self.tick_ms();
        }
    }

    /// Steps the room once at its deadline, without clients (for raw peers).
    pub fn step_room(&mut self) -> (StepReport, PublishReport) {
        self.now = self.now.max(self.room.next_deadline_us());
        let s = self.room.step(self.now);
        let p = self.room.publish();
        while let Some(e) = self.room.peek_effect() {
            self.effects.push(*e);
            self.room.effect_sent();
        }
        while self.room.retired().is_some() {}
        self.steps.push(s);
        self.pubs.push(p);
        (s, p)
    }
}

// ---- Replay of a captured server stream ---------------------------------------------------------

pub struct Replay {
    pub world: rb_sim_world::World,
    /// Every applied tick, decoded from the relay.
    pub ticks: Vec<rb_sim_netcode::TickInputs>,
    /// (tick, hash sent by the room, hash of the replay).
    pub hashes: Vec<(u32, u64, u64)>,
}

/// Loads the full state of a captured stream (Welcome + chunks), then applies its relay blocks
/// to a fresh `World` with nothing but `to_commands` (the §8 "direct replay").
pub fn replay(log: &[Bytes]) -> Replay {
    use rb_sim_netcode::{
        RelayReader, StateAssembler, StateChunk, TickInputs, Welcome, to_commands,
    };
    let mut world = None;
    let mut asm = StateAssembler::new();
    let mut prev = TickInputs::default();
    let mut ticks = Vec::new();
    let mut hashes = Vec::new();
    let mut per_tick: Vec<u64> = Vec::new();
    for m in log {
        match peek_tag(m).unwrap() {
            MsgTag::Welcome => {
                let w: Welcome = decode_control(m).unwrap();
                let mut cfg = rb_sim_netcode::online_world(w.world_cfg).unwrap();
                cfg.seed = w.seed;
                if w.state_len > 0 {
                    asm.begin(w.state_tick, w.state_len);
                }
                if world.is_none() {
                    world = Some(rb_sim_world::World::new(cfg).unwrap());
                }
            }
            MsgTag::StateChunk => {
                let c: StateChunk<'_> = decode_control(m).unwrap();
                if let Some(state) = asm.push(&c).unwrap() {
                    let w = world.as_mut().unwrap();
                    w.load(state).unwrap();
                    prev = TickInputs::from_world(w);
                }
            }
            MsgTag::Relay => {
                let w = world.as_mut().unwrap();
                let (h, mut r) = RelayReader::new(m).unwrap();
                let mut cur = TickInputs::default();
                while r.next_block(&prev, &mut cur).unwrap() {
                    assert_eq!(cur.tick, w.tick_count() + 1, "relay gap");
                    let mut cmds =
                        [rb_sim_contract::Command::default(); rb_sim_netcode::MAX_TICK_COMMANDS];
                    let n = to_commands(&cur, &mut cmds);
                    w.apply(&cmds[..n]);
                    w.tick();
                    ticks.push(cur);
                    per_tick.push(w.state_hash());
                    prev = cur;
                }
                if let Some((tick, hash)) = h.hash {
                    let i = ticks
                        .iter()
                        .rposition(|t| t.tick == tick)
                        .expect("hash tick not in the replay");
                    hashes.push((tick, hash, per_tick[i]));
                }
            }
            _ => {}
        }
    }
    Replay {
        world: world.unwrap(),
        ticks,
        hashes,
    }
}
