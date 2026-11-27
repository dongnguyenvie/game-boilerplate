//! One light bot per task: Hello, Welcome (and the full state in relay), then one `Input` per
//! tick. It decodes every `Relay` / `StateDelta` and checks tick continuity, but runs no sim.

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use rb_game_ticket::{JoinClaims, TICKET_EXPIRY_MS, TicketSigner};
use rb_sim_netcode::{
    ClockSync, Control, DeltaReader, Hello, InputFrame, Kick, LeadController, Leave, MatchEvent,
    MsgTag, NET_PROTO_VERSION, NetMode, Ping, Pong, QEntity, Record, Reject, RelayReader,
    ResyncReason, ResyncRequest, StateAssembler, StateChunk, TickInputs, Welcome, decode_control,
    encode_control, encode_input, net_fingerprint, peek_tag, sync_ids,
};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{Duration, MissedTickBehavior, interval_at};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use crate::args::Args;
use crate::input::InputGen;
use crate::stats::{BotStats, Lost, Outcome};

const PING_EVERY: Duration = Duration::from_millis(500);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Shared by every bot of a run.
pub struct RunContext {
    pub args: Args,
    pub signer: TicketSigner,
    /// Makes the match ids of this run new to the node.
    pub run_id: u64,
    /// The clock of `Ping.client_us` and the verify bots.
    pub epoch: Instant,
}

impl RunContext {
    pub fn now_us(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }
}

/// Who a bot is.
#[derive(Clone, Copy, Debug)]
pub struct Seat {
    pub room: u32,
    pub slot: u8,
    /// The room's match count so far (`--rematch`): each one is a new match id.
    pub generation: u32,
}

impl Seat {
    pub fn input_seed(self, run_seed: u64) -> u64 {
        run_seed ^ (u64::from(self.room) << 8) ^ u64::from(self.slot)
    }
}

fn ticket(ctx: &RunContext, seat: Seat) -> Vec<u8> {
    let mut match_id = [0u8; 16];
    match_id[..8].copy_from_slice(&ctx.run_id.to_le_bytes());
    let seed = (ctx.args.seed as u32).wrapping_add(seat.generation.wrapping_mul(0x9e37_79b9));
    match_id[8..12].copy_from_slice(&seed.to_le_bytes());
    match_id[12..].copy_from_slice(&seat.room.to_le_bytes());
    let mut user_id = match_id;
    user_id[8] = seat.slot;
    user_id[9] = 0xB0;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let claims = JoinClaims {
        match_id,
        user_id,
        slot: seat.slot,
        exp_unix_ms: now_ms + TICKET_EXPIRY_MS,
    };
    let nonce = ctx.run_id
        ^ (u64::from(seat.generation) << 40)
        ^ (u64::from(seat.room) << 8)
        ^ u64::from(seat.slot);
    ctx.signer.sign(&claims, &ctx.args.server_id, nonce)
}

/// Opens the socket and sends `Hello`. `None` when the node cannot be reached.
pub async fn connect(ctx: &RunContext, seat: Seat, hello: Option<Bytes>) -> Option<Ws> {
    let config = WebSocketConfig::default()
        .read_buffer_size(8 * 1024)
        .write_buffer_size(0);
    let open = connect_async_with_config(ctx.args.server.as_str(), Some(config), true);
    let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, open)
        .await
        .ok()?
        .ok()?;
    let hello = match hello {
        Some(h) => h,
        None => {
            let ticket = ticket(ctx, seat);
            control(&Hello {
                proto: NET_PROTO_VERSION,
                fingerprint: net_fingerprint(),
                ticket: &ticket,
                resume_tick: None,
                build: 0,
            })?
        }
    };
    ws.send(Message::Binary(hello)).await.ok()?;
    Some(ws)
}

/// The `Hello` of a verify bot, queued by its `ClientSession`.
pub fn signed_ticket(ctx: &RunContext, seat: Seat) -> Vec<u8> {
    ticket(ctx, seat)
}

pub fn control<T: Control + serde::Serialize>(msg: &T) -> Option<Bytes> {
    let mut buf = vec![0u8; T::TAG.max_size()];
    let n = encode_control(msg, &mut buf).ok()?;
    buf.truncate(n);
    Some(Bytes::from(buf))
}

/// What the bot keeps of the match.
struct Light {
    welcome: Welcome,
    clock: ClockSync,
    lead: LeadController,
    dt_us: u32,
    /// The newest own input tick.
    input_tick: u32,
    first_input: u32,
    acked_input: u32,
    /// Fractions of a tick the lead controller's rate asks for.
    drift: f32,
    /// Ticks still to skip after a snap backwards.
    hold: u32,
    recent: [InputFrame; 8],
    /// The newest server tick received (state included).
    server_tick: u32,
    /// Set once the stream has a tick to be continuous with.
    synced: bool,
    last_frame_us: u64,
    assembler: StateAssembler,
    prev: TickInputs,
    /// State sync: the delta baselines.
    baselines: Vec<Option<QEntity>>,
    resyncing: bool,
}

impl Light {
    fn new(w: Welcome) -> Self {
        let mut assembler = StateAssembler::new();
        let relay = w.mode == NetMode::Relay;
        if relay {
            assembler.begin(w.state_tick, w.state_len);
        }
        let ids = if relay {
            0
        } else {
            sync_ids(rb_sim_netcode::online_world(w.world_cfg).map_or(0, |c| c.projectile_cap))
        };
        let start = w.server_tick.saturating_add(2);
        Self {
            clock: ClockSync::new(w.tick_hz),
            lead: LeadController::default(),
            dt_us: 1_000_000 / u32::from(w.tick_hz.max(1)),
            input_tick: start,
            first_input: start + 1,
            acked_input: start,
            drift: 0.0,
            hold: 0,
            recent: [InputFrame::default(); 8],
            server_tick: w.state_tick,
            synced: false,
            last_frame_us: 0,
            assembler,
            prev: TickInputs::default(),
            baselines: vec![None; ids as usize],
            resyncing: false,
            welcome: w,
        }
    }

    /// A Relay or StateDelta arrived with ticks `first ..= newest`.
    fn frame(&mut self, first: u32, newest: u32, now_us: u64, stats: &mut BotStats) {
        if self.synced {
            stats.tick_gaps += u64::from(first.saturating_sub(self.server_tick + 1));
        }
        if self.last_frame_us != 0 {
            stats
                .frame_gap_us
                .saturating_record(now_us.saturating_sub(self.last_frame_us).max(1));
        }
        self.synced = true;
        self.last_frame_us = now_us;
        self.server_tick = newest;
        stats.frames += 1;
    }

    fn feedback(&mut self, ack_input_tick: u32, lead_100us: i16) {
        self.acked_input = self.acked_input.max(ack_input_tick);
        self.lead.on_feedback(
            lead_100us,
            self.clock.rtt_us(),
            self.clock.jitter_us(),
            self.dt_us,
        );
    }

    fn on_relay(&mut self, msg: &[u8], now_us: u64, stats: &mut BotStats) -> bool {
        let Ok((header, mut reader)) = RelayReader::new(msg) else {
            return false;
        };
        let first = reader.next_tick();
        let mut cur = TickInputs::default();
        loop {
            match reader.next_block(&self.prev, &mut cur) {
                Ok(true) => self.prev = cur,
                Ok(false) => break,
                Err(_) => return false,
            }
        }
        self.frame(first, header.newest_tick, now_us, stats);
        self.feedback(header.ack_input_tick, header.lead_100us);
        true
    }

    fn on_delta(&mut self, msg: &[u8], now_us: u64, stats: &mut BotStats) -> bool {
        let Ok((header, mut reader)) = DeltaReader::new(msg) else {
            return false;
        };
        loop {
            let held = &self.baselines;
            let base = |id: u16| held.get(usize::from(id)).copied().flatten();
            let (id, value) = match reader.next(base) {
                Ok(Some(Record::Upsert(e))) => (e.id, Some(e)),
                Ok(Some(Record::Remove(id))) => (id, None),
                Ok(None) => break,
                Err(_) => return false,
            };
            match self.baselines.get_mut(usize::from(id)) {
                Some(slot) => *slot = value,
                None => return false,
            }
        }
        self.frame(header.tick, header.tick, now_us, stats);
        self.feedback(header.ack_input_tick, header.lead_100us);
        true
    }

    /// The `Input` messages of one timer tick: usually one; the lead controller adds or skips
    /// a tick now and then.
    fn inputs(&mut self, inputs: &mut InputGen, out: &mut Vec<Bytes>) {
        let snap = self.lead.snap_ticks();
        if snap > 0 {
            self.input_tick = self.input_tick.saturating_add(snap as u32);
            self.first_input = self.input_tick + 1;
        } else {
            self.hold += snap.unsigned_abs();
        }
        self.drift += self.lead.rate() - 1.0;
        let mut due = 1u32;
        if self.drift >= 1.0 {
            self.drift -= 1.0;
            due += 1;
        } else if self.drift <= -1.0 {
            self.drift += 1.0;
            due -= 1;
        }
        let held = self.hold.min(due);
        self.hold -= held;
        for _ in 0..due - held {
            self.input_tick += 1;
            let tick = self.input_tick;
            self.recent[tick as usize % 8] = inputs.next();
            let n = u32::from(self.welcome.input_redundancy)
                .clamp(1, 8)
                .min(tick.saturating_sub(self.acked_input))
                .min(tick.saturating_sub(self.first_input) + 1)
                .max(1);
            let mut frames = [InputFrame::default(); 8];
            for (i, f) in frames.iter_mut().take(n as usize).enumerate() {
                *f = self.recent[(tick - i as u32) as usize % 8];
            }
            let mut buf = [0u8; 80];
            if let Ok(len) = encode_input(&mut buf, tick, self.server_tick, &frames[..n as usize]) {
                out.push(Bytes::copy_from_slice(&buf[..len]));
            }
        }
    }
}

/// The next binary message; `None` when the socket is gone.
pub async fn next_binary<S>(rx: &mut S) -> Option<Bytes>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match rx.next().await?.ok()? {
            Message::Binary(b) => return Some(b),
            Message::Close(_) => return None,
            _ => {}
        }
    }
}

/// Runs one light bot until the run stops or its connection ends.
pub async fn run(ctx: Arc<RunContext>, seat: Seat, mut stop: watch::Receiver<bool>) -> BotStats {
    let mut stats = BotStats::default();
    let mut seat = seat;
    loop {
        stats.outcome = tokio::select! {
            o = play(&ctx, seat, &mut stats, stop.clone()) => o,
            // Stopping while still joining.
            _ = async {
                let _ = stop.wait_for(|s| *s).await;
                tokio::time::sleep(CONNECT_TIMEOUT).await;
            } => Outcome::Stopped,
        };
        if !(ctx.args.rematch && stats.outcome == Outcome::Ended && !*stop.borrow()) {
            return stats;
        }
        stats.matches += 1;
        seat.generation += 1;
    }
}

async fn play(
    ctx: &RunContext,
    seat: Seat,
    stats: &mut BotStats,
    mut stop: watch::Receiver<bool>,
) -> Outcome {
    let Some(mut ws) = connect(ctx, seat, None).await else {
        return Outcome::Disconnected(Lost::Connect);
    };
    // Welcome, or a Reject.
    let first = tokio::time::timeout(CONNECT_TIMEOUT, next_binary(&mut ws)).await;
    let first = match first {
        Ok(Some(m)) => m,
        Ok(None) => return Outcome::Disconnected(Lost::Closed),
        Err(_) => return Outcome::Disconnected(Lost::NoWelcome),
    };
    stats.bytes_in += first.len() as u64;
    if let Ok(r) = decode_control::<Reject>(&first) {
        return Outcome::Rejected(r.code);
    }
    let Ok(welcome) = decode_control::<Welcome>(&first) else {
        return Outcome::Disconnected(Lost::NotWelcome);
    };
    if welcome.world_cfg != ctx.args.scenario.mode {
        return Outcome::WrongMode;
    }
    let joined = ctx.now_us();
    let mut light = Light::new(welcome);
    let mut inputs = InputGen::new(ctx.args.input, seat.input_seed(ctx.args.seed));
    let (mut tx, mut rx) = ws.split();

    let period = Duration::from_micros(u64::from(light.dt_us));
    // Spread the bots of a room over the tick.
    let phase = period * u32::from(seat.slot) / u32::from(ctx.args.scenario.bots_per_room);
    let mut ticker = interval_at(tokio::time::Instant::now() + phase, period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Burst);
    let mut pinger = interval_at(tokio::time::Instant::now(), PING_EVERY);
    pinger.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut out: Vec<Bytes> = Vec::with_capacity(8);
    let mut ended = false;

    let outcome = loop {
        tokio::select! {
            _ = stop.wait_for(|s| *s) => {
                if let Some(bye) = control(&Leave {}) {
                    out.push(bye);
                }
                break Outcome::Stopped;
            }
            m = next_binary(&mut rx) => {
                let Some(m) = m else {
                    break if ended { Outcome::Ended } else { Outcome::Disconnected(Lost::Closed) };
                };
                let now = ctx.now_us();
                stats.bytes_in += m.len() as u64;
                let ok = match peek_tag(&m) {
                    Ok(MsgTag::Relay) => light.on_relay(&m, now, stats),
                    Ok(MsgTag::StateDelta) => light.resyncing || light.on_delta(&m, now, stats),
                    Ok(MsgTag::StateChunk) => decode_control::<StateChunk<'_>>(&m)
                        .and_then(|c| {
                            let tick = c.state_tick;
                            if light.assembler.push(&c)?.is_some() {
                                light.server_tick = tick;
                                light.synced = true;
                                light.resyncing = false;
                                light.prev = TickInputs::default();
                            }
                            Ok(())
                        })
                        .is_ok(),
                    // After a state-sync resync: the server starts from full records.
                    Ok(MsgTag::Welcome) => {
                        light.baselines.fill(None);
                        light.resyncing = false;
                        true
                    }
                    Ok(MsgTag::Pong) => decode_control::<Pong>(&m)
                        .map(|p| {
                            let rtt = (now as u32).wrapping_sub(p.client_us);
                            stats.rtt_us.saturating_record(u64::from(rtt).max(1));
                            light.clock.on_pong(&p, now);
                        })
                        .is_ok(),
                    Ok(MsgTag::MatchEvent) => {
                        if let Ok(MatchEvent::Ended { .. }) = decode_control(&m) {
                            ended = true;
                        }
                        true
                    }
                    Ok(MsgTag::Kick) => {
                        if let Ok(k) = decode_control::<Kick>(&m) && !ended {
                            eprintln!("loadbot: bot {seat:?} kicked: {:?}", k.reason);
                        }
                        break if ended { Outcome::Ended } else { Outcome::Disconnected(Lost::Kicked) };
                    }
                    _ => false,
                };
                if !ok {
                    stats.decode_errors += 1;
                    if !light.resyncing {
                        light.resyncing = true;
                        light.synced = false;
                        stats.resyncs += 1;
                        let ask = ResyncRequest {
                            reason: ResyncReason::Decode,
                            tick: light.server_tick,
                            client_hash: 0,
                        };
                        if let Some(f) = control(&ask) {
                            out.push(f);
                        }
                    }
                }
            }
            _ = ticker.tick() => light.inputs(&mut inputs, &mut out),
            _ = pinger.tick() => {
                if let Some(f) = control(&Ping { client_us: ctx.now_us() as u32 }) {
                    out.push(f);
                }
            }
        }
        if !out.is_empty() {
            let mut sent = true;
            for f in out.drain(..) {
                stats.bytes_out += f.len() as u64;
                sent &= tx.feed(Message::Binary(f)).await.is_ok();
            }
            if !sent || tx.flush().await.is_err() {
                break if ended {
                    Outcome::Ended
                } else {
                    Outcome::Disconnected(Lost::Send)
                };
            }
        }
    };
    // Summed over matches (`--rematch`), like the byte counters.
    stats.joined_us += ctx.now_us().saturating_sub(joined);
    for f in out.drain(..) {
        stats.bytes_out += f.len() as u64;
        let _ = tx.feed(Message::Binary(f)).await;
    }
    // Keep reading until the server's close (at most 1 s): a bot that stops reading while it
    // closes leaves frames queued on the node.
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = tx.close().await;
        while next_binary(&mut rx).await.is_some() {}
    })
    .await;
    outcome
}
