//! The client protocol state machine (§5.10.1). Time is passed in (µs on the caller's clock).

mod predict;
mod replica;
mod sync;

pub use predict::Predictor;
pub use replica::Replica;

use rb_sim_contract::Layout;
use rb_sim_world::{World, WorldConfig};

use crate::NET_PROTO_VERSION;
use crate::clock::{ClockSync, LeadController};
use crate::error::DecodeError;
use crate::hash::HashCheck;
use crate::input::{InputFrame, MAX_REDUNDANCY, encode_input};
use crate::msg::{
    Control, Hello, Kick, KickReason, MatchEvent, MsgTag, NetMode, Ping, Pong, Reject, RejectCode,
    ResyncReason, ResyncRequest, StateChunk, Welcome, decode_control, encode_control, peek_tag,
};
use crate::relay::{RelayReader, TickInputs};
use crate::state::StateAssembler;

const PING_EVERY_US: u64 = 250_000;
const OUTBOX_CAP: usize = 4096;
/// Due ticks run per `advance`; more are dropped (the lead feedback recovers).
const MAX_DUE: u32 = 4;
/// Extra (catch-up) ticks run per `advance`.
const MAX_CATCH_UP: u32 = 4;
/// Catch-up ticks owed at most (the room's applied ring).
const MAX_OWED: u32 = 64;
/// The inputs the room's lead minimum spans (room `jitter.rs`).
const LEAD_WINDOW: u32 = 32;
/// The default cap of `Welcome.max_predict`: the predictor's ring (about 667 ms at 60 Hz).
pub const MAX_PREDICT_CAP: u8 = 48;
/// The prediction window never shrinks under this (the fixed window before it adapted).
const MIN_WINDOW: u8 = 16;
/// Ticks of slack in the window over the measured depth (the relay is sent after the tick,
/// rounding, a late frame).
const WINDOW_SLACK: u32 = 4;
/// The most input delay, in ticks.
pub const MAX_INPUT_DELAY: u8 = 4;
/// One tick of input delay per this many ticks of RTT (4: none under ~67 ms at 60 Hz, 2 at
/// 150 ms, 4 at 270 ms and over).
const DELAY_PER_RTT_TICKS: u32 = 4;
/// What a TCP retransmit adds to a held stream over one RTT (fast retransmit after a few
/// segments): the window covers one without stalling.
const RETRANSMIT_US: u32 = 20_000;

pub struct ClientConfig {
    /// The world of a mode id (seed and tick rate come from `Welcome`).
    pub world: fn(mode: u16) -> Option<WorldConfig>,
    /// Upper bound for `Welcome.max_predict` (default `MAX_PREDICT_CAP`): the largest
    /// prediction window. The window itself follows the RTT (`ClientSession::adapt`).
    pub max_predict_cap: u8,
    /// Adaptive input delay (default on); off, own inputs apply on the tick they are sent for.
    pub input_delay: bool,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            world: crate::online_world,
            max_predict_cap: MAX_PREDICT_CAP,
            input_delay: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseCause {
    Rejected(RejectCode),
    Kicked(KickReason),
    /// The server sent something this client cannot follow.
    Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientState {
    Idle,
    AwaitWelcome,
    Loading,
    Running,
    Resyncing,
    Closed(CloseCause),
}

impl ClientState {
    /// The `net_state()` code: 0 Idle, 1 AwaitWelcome, 2 Loading, 3 Running, 4 Resyncing,
    /// 5 Closed.
    pub fn code(&self) -> u32 {
        match self {
            Self::Idle => 0,
            Self::AwaitWelcome => 1,
            Self::Loading => 2,
            Self::Running => 3,
            Self::Resyncing => 4,
            Self::Closed(_) => 5,
        }
    }

    /// The `NetStats.close` code: 0 open, 1 protocol, 100 + `RejectCode`, 200 + `KickReason`.
    pub fn close_code(&self) -> u32 {
        match self {
            Self::Closed(CloseCause::Protocol) => 1,
            Self::Closed(CloseCause::Rejected(c)) => 100 + *c as u32,
            Self::Closed(CloseCause::Kicked(k)) => 200 + *k as u32,
            _ => 0,
        }
    }
}

/// Read by JS through `net_stats_ptr()`: all fields 4 bytes, layout from `Layout`.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Layout)]
pub struct NetStats {
    pub state: u32,
    pub close: u32,
    pub slot: u32,
    pub tick_hz: u32,
    pub rtt_us: u32,
    pub jitter_us: u32,
    /// Server lead feedback, µs (positive: inputs arrive early).
    pub lead_us: i32,
    pub lead_target_us: i32,
    pub rate: f32,
    pub confirmed_tick: u32,
    pub predicted_tick: u32,
    pub rollbacks: u32,
    pub rollback_ticks: u32,
    pub max_depth: u32,
    pub stalls: u32,
    pub resyncs: u32,
    pub snaps: u32,
    pub bytes_in: u32,
    pub bytes_out: u32,
    pub msgs_in: u32,
    pub msgs_out: u32,
    pub dropped_out: u32,
    /// 1 once `MatchEvent::Ended` arrived.
    pub ended: u32,
    pub winner: i32,
    /// Ticks between the newest own input sent and the predicted tick (adaptive input delay).
    pub input_delay: u32,
    /// The prediction window in ticks (adapts to the RTT; stalls past it).
    pub window: u32,
}

pub struct ClientSession {
    cfg: ClientConfig,
    state: ClientState,
    welcome: Welcome,
    welcome_at_us: u64,
    world_cfg: Option<WorldConfig>,
    dt_us: u32,
    assembler: StateAssembler,
    predictor: Option<Predictor>,
    /// Set in a state-sync match.
    sync: Option<Box<sync::SyncSession>>,
    clock: ClockSync,
    lead: LeadController,
    hashes: HashCheck,
    next_tick_us: u64,
    last_ping_us: u64,
    catch_up: u32,
    hold: u32,
    /// First tick this client predicted with its own input (since the last state load).
    first_local: u32,
    /// Newest own input tick the server acknowledged.
    acked_input: u32,
    /// Newest tick an own input was queued for; the prediction runs `input_delay` behind it.
    /// The local tick clock and the room's lead feedback pace this tick.
    input_tick: u32,
    input_delay: u8,
    /// The predictor's confirmed state is good to resume from (no resync pending).
    resumable: bool,
    /// Lead feedback counts once the room's tick reached this (0: at once).
    lead_from: u32,
    out: Vec<u8>,
    stats: NetStats,
    desync: DesyncDump,
}

/// The client's side of the last desync: its state at the tick whose hash the room disagreed
/// with (`docs/debug.md`). The room keeps its side in an agent debug build; `state_diff` compares
/// the two.
#[derive(Debug, Default)]
pub struct DesyncDump {
    /// Desyncs seen; 0: `state` is empty.
    pub count: u32,
    pub tick: u32,
    pub client_hash: u64,
    pub server_hash: u64,
    /// `World::save_into` bytes after `tick`; reserved when the first state loads.
    pub state: Vec<u8>,
}

impl ClientSession {
    pub fn new(cfg: ClientConfig) -> Self {
        Self {
            cfg,
            state: ClientState::Idle,
            welcome: Welcome::default(),
            welcome_at_us: 0,
            world_cfg: None,
            dt_us: 16_667,
            assembler: StateAssembler::new(),
            predictor: None,
            sync: None,
            clock: ClockSync::new(60),
            lead: LeadController::default(),
            hashes: HashCheck::default(),
            next_tick_us: 0,
            last_ping_us: 0,
            catch_up: 0,
            hold: 0,
            first_local: 0,
            acked_input: 0,
            input_tick: 0,
            input_delay: 0,
            resumable: false,
            lead_from: 0,
            out: Vec::with_capacity(OUTBOX_CAP),
            stats: NetStats::default(),
            desync: DesyncDump::default(),
        }
    }

    /// Starts (or restarts, on reconnect) the handshake: queues `Hello`.
    pub fn hello(&mut self, ticket: &[u8], fingerprint: u64, now_us: u64) {
        self.out.clear();
        self.hashes.clear();
        // A resume keeps the clock samples: the same match, the same server clock, and the
        // restart needs the RTT and the server tick (without them it restarted ~RTT late and
        // stalled for seconds, docs/decisions.md).
        if !self.resumable || self.predictor.is_none() {
            self.clock.reset();
        }
        self.lead.reset();
        self.catch_up = 0;
        self.hold = 0;
        self.stats.ended = 0;
        self.stats.winner = -1;
        self.last_ping_us = now_us;
        // Session resume: keep the world and ask the room to relay from our confirmed tick.
        let resume_tick = self
            .predictor
            .as_ref()
            .filter(|_| self.resumable)
            .map(Predictor::confirmed_tick);
        let hello = Hello {
            proto: NET_PROTO_VERSION,
            fingerprint,
            ticket,
            resume_tick,
            build: 0,
        };
        self.push_control(&hello);
        self.state = ClientState::AwaitWelcome;
        self.sync_stats();
    }

    pub fn state(&self) -> &ClientState {
        &self.state
    }

    /// Agent debug: makes this client's state differ from the room's (`World::debug_nudge`); the
    /// next checked hash reports a desync and the resync repairs it. False without a predictor.
    pub fn debug_nudge(&mut self) -> bool {
        self.predictor
            .as_mut()
            .map(Predictor::debug_nudge)
            .is_some()
    }

    /// The last desync (`count` 0: none yet).
    pub fn desync(&self) -> &DesyncDump {
        &self.desync
    }

    pub fn stats(&self) -> &NetStats {
        &self.stats
    }

    /// The predicted world (Running, Resyncing).
    pub fn world(&self) -> Option<&World> {
        match self.state {
            ClientState::Running | ClientState::Resyncing => {
                self.predictor.as_ref().map(Predictor::world)
            }
            _ => None,
        }
    }

    pub fn slot(&self) -> u8 {
        self.welcome.slot
    }

    pub fn confirmed_tick(&self) -> u32 {
        if let Some(s) = &self.sync {
            return s.newest_tick();
        }
        self.predictor.as_ref().map_or(0, Predictor::confirmed_tick)
    }

    pub fn predicted_tick(&self) -> u32 {
        if let Some(s) = &self.sync {
            return s.tick;
        }
        self.predictor.as_ref().map_or(0, Predictor::predicted_tick)
    }

    /// The next local tick deadline (0 when not running).
    pub fn next_wakeup_us(&self) -> u64 {
        match self.state {
            ClientState::Running | ClientState::Resyncing => self.next_tick_us,
            _ => 0,
        }
    }

    /// Queued messages, `[len u16 LE][msg]…`.
    pub fn outgoing(&self) -> &[u8] {
        &self.out
    }

    pub fn clear_outgoing(&mut self) {
        self.out.clear();
    }

    /// Copies as many whole queued messages as fit into `out` and drains them. Returns bytes.
    pub fn take_outgoing(&mut self, out: &mut [u8]) -> usize {
        let mut at = 0;
        while at + 2 <= self.out.len() {
            let len = usize::from(u16::from_le_bytes([self.out[at], self.out[at + 1]]));
            if at + 2 + len > out.len() {
                break;
            }
            at += 2 + len;
        }
        out[..at].copy_from_slice(&self.out[..at]);
        self.out.drain(..at);
        at
    }

    fn push_raw(&mut self, msg: &[u8]) {
        if self.out.len() + 2 + msg.len() > OUTBOX_CAP {
            self.stats.dropped_out += 1;
            return;
        }
        self.out
            .extend_from_slice(&(msg.len() as u16).to_le_bytes());
        self.out.extend_from_slice(msg);
        self.stats.msgs_out += 1;
        self.stats.bytes_out = self.stats.bytes_out.wrapping_add(msg.len() as u32);
    }

    fn push_control<T: Control + serde::Serialize>(&mut self, msg: &T) {
        let mut buf = [0u8; 1024];
        if let Ok(n) = encode_control(msg, &mut buf) {
            self.push_raw(&buf[..n]);
        }
    }

    fn close(&mut self, cause: CloseCause) {
        self.state = ClientState::Closed(cause);
        self.sync_stats();
    }

    fn request_resync(&mut self, reason: ResyncReason, tick: u32, client_hash: u64) {
        self.push_control(&ResyncRequest {
            reason,
            tick,
            client_hash,
        });
        self.hashes.clear();
        self.state = ClientState::Resyncing;
        self.resumable = false;
        self.stats.resyncs += 1;
    }

    pub fn on_message(&mut self, msg: &[u8], now_us: u64) -> Result<(), DecodeError> {
        self.stats.msgs_in += 1;
        self.stats.bytes_in = self.stats.bytes_in.wrapping_add(msg.len() as u32);
        let tag = peek_tag(msg)?;
        let r = match tag {
            MsgTag::Welcome => self.on_welcome(decode_control(msg)?, now_us),
            MsgTag::StateChunk => {
                let c: StateChunk<'_> = decode_control(msg)?;
                self.on_chunk(&c, now_us)
            }
            MsgTag::Relay => self.on_relay(msg),
            MsgTag::StateDelta => self.on_state_delta(msg),
            MsgTag::Pong => {
                let p: Pong = decode_control(msg)?;
                self.clock.on_pong(&p, now_us);
                Ok(())
            }
            MsgTag::Reject => {
                let r: Reject = decode_control(msg)?;
                self.close(CloseCause::Rejected(r.code));
                Ok(())
            }
            MsgTag::Kick => {
                let k: Kick = decode_control(msg)?;
                self.close(CloseCause::Kicked(k.reason));
                Ok(())
            }
            MsgTag::MatchEvent => {
                if let MatchEvent::Ended { winner, .. } = decode_control(msg)? {
                    self.stats.ended = 1;
                    self.stats.winner = winner.map_or(-1, i32::from);
                }
                Ok(())
            }
            // Client-to-server tags.
            _ => Err(DecodeError::BadTag),
        };
        self.sync_stats();
        r
    }

    fn on_welcome(&mut self, w: Welcome, now_us: u64) -> Result<(), DecodeError> {
        // A state-sync resync is answered by a new Welcome.
        let resync = self.state == ClientState::Resyncing
            && self.sync.is_some()
            && w.mode == NetMode::StateSync;
        if self.state != ClientState::AwaitWelcome && !resync {
            return Err(DecodeError::BadValue);
        }
        let cfg = (self.cfg.world)(w.world_cfg);
        let Some(mut cfg) = cfg.filter(|_| w.proto == NET_PROTO_VERSION) else {
            self.close(CloseCause::Protocol);
            return Err(DecodeError::BadValue);
        };
        cfg.seed = w.seed;
        cfg.tick_hz = u32::from(w.tick_hz);
        if w.mode == NetMode::StateSync {
            return self.start_sync(w, cfg.projectile_cap, now_us);
        }
        self.sync = None;
        if let Some(p) = &self.predictor
            && p.world().config() != &cfg
        {
            // Another match: a new world.
            self.predictor = None;
        }
        self.world_cfg = Some(cfg);
        self.welcome = w;
        self.welcome_at_us = now_us;
        self.dt_us = 1_000_000 / u32::from(w.tick_hz.max(1));
        if w.state_len != 0 || !self.clock.has_rate(w.tick_hz) {
            self.clock = ClockSync::new(w.tick_hz);
        }
        self.push_control(&Ping {
            client_us: now_us as u32,
        });
        self.last_ping_us = now_us;
        if w.state_len == 0 {
            // Session resume (§5.3.4): the room relays from `state_tick + 1`, our confirmed tick.
            let resumable = self
                .predictor
                .as_ref()
                .is_some_and(|p| p.confirmed_tick() == w.state_tick && p.slot() == w.slot);
            if !resumable {
                self.close(CloseCause::Protocol);
                return Err(DecodeError::BadValue);
            }
            let target = self.start_running(w.state_tick, true, now_us);
            // The room's lead is a minimum over its last 32 inputs; until the room is 32 ticks
            // past the restart target it covers the backlog resent for ticks it already passed
            // (late by design), and snapping on it ran the clock ~5 ticks early (docs/decisions.md).
            self.lead_from = target.saturating_add(LEAD_WINDOW);
            return Ok(());
        }
        self.assembler.begin(w.state_tick, w.state_len);
        self.state = ClientState::Loading;
        Ok(())
    }

    fn on_chunk(&mut self, c: &StateChunk<'_>, now_us: u64) -> Result<(), DecodeError> {
        if self.sync.is_some() {
            return Err(DecodeError::BadValue); // State sync has no state transfer.
        }
        match self.state {
            ClientState::Loading | ClientState::Resyncing => {}
            // A state the room sends on its own (the relay range left its ring, or a resume it
            // could not serve from the ring): keep the local clock, load it like a resync.
            ClientState::Running if c.offset == 0 => {
                self.hashes.clear();
                self.resumable = false;
                self.state = ClientState::Resyncing;
                self.stats.resyncs += 1;
            }
            _ => return Err(DecodeError::BadValue),
        }
        let Some(state) = self.assembler.push(c)? else {
            return Ok(());
        };
        let Some(cfg) = self.world_cfg else {
            return Err(DecodeError::BadValue);
        };
        let max_predict = self
            .welcome
            .max_predict
            .min(self.cfg.max_predict_cap)
            .max(1);
        let loaded = match &mut self.predictor {
            Some(p) => p.reset(state).is_ok(),
            None => match World::new(cfg) {
                Ok(mut world) => {
                    let ok = world.load(state).is_ok();
                    let size = world.state_size_max() as usize;
                    self.desync.state.reserve(size);
                    self.predictor = Some(Predictor::new(world, self.welcome.slot, max_predict));
                    ok
                }
                Err(_) => false,
            },
        };
        if !loaded {
            self.close(CloseCause::Protocol);
            return Err(DecodeError::BadValue);
        }
        self.start_running(c.state_tick, false, now_us);
        Ok(())
    }

    /// Sets the initial predicted tick (§5.10.3) as a catch-up count, and starts the local clock.
    /// Returns the target predicted tick.
    fn start_running(&mut self, state_tick: u32, resume: bool, now_us: u64) -> u32 {
        let dt = u64::from(self.dt_us);
        let est = match self.clock.server_tick_q8(now_us) {
            Some(q8) => q8 >> 8,
            None => {
                let elapsed = now_us.saturating_sub(self.welcome_at_us) / dt;
                self.welcome.server_tick.saturating_add(elapsed as u32 + 2)
            }
        };
        let rtt = u64::from(self.clock.rtt_us());
        let margin = u64::from((2 * self.clock.jitter_us()).max(2000));
        let ahead = (rtt / 2 + margin).div_ceil(dt) as u32;
        let target = est.saturating_add(ahead);
        // On a resume the inputs are already past `state_tick`. Ticks past the window stall and
        // stay owed; confirmed ones the backlog brings in pay them off (`on_relay`).
        // A state load resets the prediction to `state_tick` (and re-sends the inputs after it);
        // a resume keeps the predictor and the inputs queued ahead of it.
        let from = match &self.predictor {
            Some(p) if resume => p.predicted_tick().max(self.input_tick).max(state_tick),
            Some(p) => p.predicted_tick().max(state_tick),
            None => state_tick,
        };
        self.input_tick = from;
        self.adapt();
        self.catch_up = target.saturating_sub(from).min(MAX_OWED);
        self.hold = 0;
        self.first_local = state_tick + 1;
        self.acked_input = state_tick;
        self.next_tick_us = now_us + dt;
        self.hashes.clear();
        self.state = ClientState::Running;
        self.resumable = true;
        self.lead_from = 0;
        target
    }

    fn on_relay(&mut self, msg: &[u8]) -> Result<(), DecodeError> {
        match self.state {
            ClientState::Running => {}
            // Frames in flight before the resync's state: the state replaces them.
            ClientState::Resyncing => return Ok(()),
            _ => return Err(DecodeError::BadValue),
        }
        let Some(p) = self.predictor.as_mut() else {
            return Err(DecodeError::BadValue);
        };
        let (header, mut reader) = match RelayReader::new(msg) {
            Ok(v) => v,
            Err(e) => {
                let tick = p.confirmed_tick();
                self.request_resync(ResyncReason::Decode, tick, 0);
                return Err(e);
            }
        };
        let first = reader.next_tick();
        let confirmed = p.confirmed_tick();
        let mut prev = if first.wrapping_sub(1) == confirmed {
            *p.last_confirmed()
        } else if let Some(t) = p.confirmed_inputs(first.wrapping_sub(1)) {
            *t
        } else {
            self.request_resync(ResyncReason::Gap, confirmed, 0);
            return Ok(());
        };
        let mut cur = TickInputs::default();
        loop {
            match reader.next_block(&prev, &mut cur) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    let tick = p.confirmed_tick();
                    self.request_resync(ResyncReason::Decode, tick, 0);
                    return Err(e);
                }
            }
            if cur.tick > p.confirmed_tick() {
                p.confirm(&cur);
            }
            prev = cur;
        }
        let depth = p.depth();
        let n = p.reconcile();
        // Confirmed ticks past the input tick move it forward (a resume's backlog, a stall):
        // catch-up ticks already done (else a resume ran ~10 ticks early).
        let inputs_from = self.input_tick;
        self.input_tick = self.input_tick.max(p.predicted_tick());
        let jumped = self.input_tick - inputs_from;
        self.catch_up = self.catch_up.saturating_sub(jumped);
        if n > 0 {
            self.stats.rollbacks += 1;
            self.stats.rollback_ticks += n;
        }
        self.stats.max_depth = self.stats.max_depth.max(depth);
        if let Some((tick, hash)) = header.hash {
            self.hashes.push(tick, hash);
        }
        let confirmed = p.confirmed_tick();
        if p.lost() {
            self.request_resync(ResyncReason::Gap, confirmed, 0);
            return Ok(());
        }
        if let Some((tick, mine, theirs)) = self.hashes.check(confirmed, |t| p.hash_at(t)) {
            if let Some(w) = p.world_at(tick) {
                let d = &mut self.desync;
                w.save_into(&mut d.state);
                d.count += 1;
                d.tick = tick;
                d.client_hash = mine;
                d.server_hash = theirs;
            }
            self.request_resync(ResyncReason::Desync, tick, mine);
            return Ok(());
        }
        self.acked_input = self.acked_input.max(header.ack_input_tick);
        self.stats.lead_us = i32::from(header.lead_100us) * 100;
        if header.newest_tick < self.lead_from {
            return Ok(());
        }
        let before = self.lead.snap_pending();
        self.lead.on_feedback(
            header.lead_100us,
            self.clock.rtt_us(),
            self.clock.jitter_us(),
            self.dt_us,
        );
        if !before && self.lead.snap_pending() {
            self.stats.snaps += 1;
        }
        Ok(())
    }

    /// Runs the predicted ticks that are due on the local tick clock with `input`, queues one
    /// `Input` per tick and a `Ping` every 250 ms. Returns the ticks stepped.
    pub fn advance(&mut self, now_us: u64, input: InputFrame) -> u32 {
        if !matches!(self.state, ClientState::Running | ClientState::Resyncing) {
            return 0;
        }
        if now_us.saturating_sub(self.last_ping_us) >= PING_EVERY_US {
            self.last_ping_us = now_us;
            self.push_control(&Ping {
                client_us: now_us as u32,
            });
        }
        let snap = self.lead.snap_ticks();
        if snap > 0 {
            self.catch_up = (self.catch_up + snap as u32).min(MAX_OWED);
        } else if snap < 0 {
            self.hold = (self.hold + snap.unsigned_abs()).min(16);
        }
        let step_us = (self.dt_us as f32 / self.lead.rate()) as u64;
        let mut due = 0;
        while now_us >= self.next_tick_us && due < MAX_DUE {
            self.next_tick_us += step_us.max(1);
            due += 1;
        }
        if now_us >= self.next_tick_us {
            // Far behind (tab in background): drop the rest, the lead feedback recovers.
            self.next_tick_us = now_us + step_us;
            self.lead.unsettle();
        }
        let extra = self.catch_up.min(MAX_CATCH_UP);
        self.catch_up -= extra;
        let mut run = due + extra;
        let held = self.hold.min(run);
        self.hold -= held;
        run -= held;
        if self.sync.is_some() {
            return self.advance_sync(now_us, run, input);
        }
        if self.state == ClientState::Resyncing {
            // Keep the local clock going; the next state restarts the prediction.
            return 0;
        }
        self.adapt();
        let delay = u32::from(self.input_delay);
        let mut stepped = 0;
        for _ in 0..run {
            let Some(p) = self.predictor.as_mut() else {
                break;
            };
            // Own input for `next`, the prediction up to `next − delay`.
            let next = self.input_tick.wrapping_add(1);
            let sim_to = next.saturating_sub(delay).max(p.predicted_tick());
            if sim_to.saturating_sub(p.confirmed_tick()) > u32::from(p.window()) {
                self.stats.stalls += 1;
                self.catch_up = (self.catch_up + 1).min(MAX_OWED);
                continue;
            }
            self.input_tick = next;
            p.set_local(next, input);
            while p.predicted_tick() < sim_to && p.step_queued() {
                stepped += 1;
            }
            self.send_input(next);
        }
        self.sync_stats();
        stepped
    }

    /// Newest tick an own input was queued for (`predicted_tick() + input_delay` once running).
    pub fn input_tick(&self) -> u32 {
        self.input_tick
    }

    /// Input delay and prediction window from the measured RTT and jitter (a few ticks of
    /// delay at 150–300 ms, none on a LAN; the window covers the RTT, up to the cap).
    fn adapt(&mut self) {
        let Some(p) = self.predictor.as_mut() else {
            return;
        };
        let rtt = self.clock.rtt_us();
        if rtt == 0 {
            return;
        }
        let dt = self.dt_us.max(1);
        let jitter = self.clock.jitter_us();
        if self.cfg.input_delay {
            // Up at each step, down only one tick under it (no flapping at a step's edge).
            let unit = DELAY_PER_RTT_TICKS * dt;
            let x = rtt;
            let d = u32::from(self.input_delay);
            let d = if x >= (d + 1) * unit {
                d + 1
            } else if d > 0 && x + dt < d * unit {
                d - 1
            } else {
                d
            };
            self.input_delay = (d as u8).min(MAX_INPUT_DELAY);
        }
        // The depth the prediction runs at: the input lead over the room (RTT/2 + lead target)
        // plus the relay's way back (RTT/2), less the input delay. On TCP a lost segment holds
        // the relay stream about one more RTT: the window covers that too (no freeze on 1 %
        // loss), and the jitter.
        let spread = (2 * rtt)
            .saturating_add(RETRANSMIT_US)
            .saturating_add(4 * jitter)
            .saturating_add(self.lead.target_us().max(0) as u32);
        let need = spread.div_ceil(dt) + WINDOW_SLACK;
        let need = need.saturating_sub(u32::from(self.input_delay));
        let window = need.clamp(u32::from(MIN_WINDOW), u32::from(p.max_window()));
        p.set_window(window as u8);
    }

    fn send_input(&mut self, tick: u32) {
        let Some(p) = self.predictor.as_ref() else {
            return;
        };
        let redundancy = usize::from(self.welcome.input_redundancy.clamp(1, MAX_REDUNDANCY as u8));
        let since_ack = tick.saturating_sub(self.acked_input).max(1) as usize;
        let since_first = (tick.saturating_sub(self.first_local) + 1) as usize;
        let n = redundancy.min(since_ack).min(since_first).max(1);
        let mut frames = [InputFrame::default(); MAX_REDUNDANCY];
        for (i, f) in frames.iter_mut().take(n).enumerate() {
            *f = p.local_input(tick - i as u32);
        }
        let ack = p.confirmed_tick();
        let mut buf = [0u8; 80];
        if let Ok(len) = encode_input(&mut buf, tick, ack, &frames[..n]) {
            self.push_raw(&buf[..len]);
        }
    }

    fn sync_stats(&mut self) {
        let s = &mut self.stats;
        s.state = self.state.code();
        s.close = self.state.close_code();
        s.slot = u32::from(self.welcome.slot);
        s.tick_hz = u32::from(self.welcome.tick_hz);
        s.rtt_us = self.clock.rtt_us();
        s.jitter_us = self.clock.jitter_us();
        s.lead_target_us = self.lead.target_us();
        s.rate = self.lead.rate();
        if let Some(p) = &self.predictor {
            s.confirmed_tick = p.confirmed_tick();
            s.predicted_tick = p.predicted_tick();
            s.window = u32::from(p.window());
            s.input_delay = self.input_tick.saturating_sub(p.predicted_tick());
        }
        if let Some(sync) = &self.sync {
            s.confirmed_tick = sync.newest_tick();
            s.predicted_tick = sync.tick;
        }
    }
}
