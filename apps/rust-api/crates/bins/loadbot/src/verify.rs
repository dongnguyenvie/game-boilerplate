//! A verify bot runs the full `ClientSession` (prediction and rollback in relay, the replica in
//! state sync) and reports the state-hash mismatches it finds.

use std::sync::Arc;

use bytes::Bytes;
use futures_util::SinkExt;
use rb_sim_netcode::client::{ClientConfig, ClientSession, ClientState, CloseCause};
use rb_sim_netcode::{
    MsgTag, ResyncReason, ResyncRequest, Welcome, decode_control, net_fingerprint, peek_tag,
};
use tokio::sync::watch;
use tokio::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

use crate::bot::{CONNECT_TIMEOUT, RunContext, Seat, connect, next_binary, signed_ticket};
use crate::input::InputGen;
use crate::netem::Lane;
use crate::stats::{BotStats, Lost, Outcome};

/// How often a session that is not running yet is looked at again.
const IDLE: Duration = Duration::from_millis(10);

/// A frame of predicted ticks takes 16.7 ms at 60 Hz: past two, the picture froze.
const FROZEN_US: u64 = 33_000;
/// A freeze someone notices.
const FREEZE_US: u64 = 100_000;

/// How long the predicted tick stood still.
#[derive(Default)]
struct Moved {
    tick: u32,
    since_us: u64,
    frozen_us: u64,
    freezes: u64,
}

impl Moved {
    fn update(&mut self, tick: u32, now_us: u64) {
        if tick == self.tick && self.since_us != 0 {
            return;
        }
        if self.since_us != 0 {
            let still = now_us.saturating_sub(self.since_us);
            if still > FROZEN_US {
                self.frozen_us += still;
            }
            if still >= FREEZE_US {
                self.freezes += 1;
            }
        }
        self.tick = tick;
        self.since_us = now_us;
    }
}

/// Takes the queued `[len u16][msg]…` of the session.
fn drain(session: &mut ClientSession, stats: &mut BotStats) -> Vec<Bytes> {
    let mut messages = Vec::new();
    let mut rest = session.outgoing();
    while let [a, b, tail @ ..] = rest {
        let len = usize::from(u16::from_le_bytes([*a, *b]));
        let Some((msg, next)) = tail.split_at_checked(len) else {
            break;
        };
        if let Ok(r) = decode_control::<ResyncRequest>(msg)
            && r.reason == ResyncReason::Desync
        {
            stats.desyncs += 1;
        }
        stats.bytes_out += msg.len() as u64;
        messages.push(Bytes::copy_from_slice(msg));
        rest = next;
    }
    session.clear_outgoing();
    messages
}

pub async fn run(ctx: Arc<RunContext>, seat: Seat, stop: watch::Receiver<bool>) -> BotStats {
    let mut stats = BotStats::default();
    let mut seat = seat;
    loop {
        stats.outcome = play(&ctx, seat, &mut stats, stop.clone()).await;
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
    let mut session = ClientSession::new(ClientConfig::default());
    let ticket = signed_ticket(ctx, seat);
    session.hello(&ticket, net_fingerprint(), ctx.now_us());
    let mut queued = drain(&mut session, stats).into_iter();
    let Some(mut ws) = connect(ctx, seat, queued.next()).await else {
        return Outcome::Disconnected(Lost::Connect);
    };
    let opened = Instant::now();
    let mut inputs = InputGen::new(ctx.args.input, seat.input_seed(ctx.args.seed));
    let mut joined = None;
    let mut ended = false;
    let mut last_frame_us = 0u64;
    let mut last_tick = None::<u32>;
    let em = ctx.args.net;
    let lane_seed = seat
        .input_seed(ctx.args.seed)
        .wrapping_mul(0x2545_f491_4f6c_dd1d);
    let mut up = Lane::new(em, lane_seed ^ 0x75);
    let mut down = Lane::new(em, lane_seed ^ 0xd0);
    let mut arrived: Vec<Bytes> = Vec::new();
    let mut moved = Moved::default();

    let outcome = 'session: loop {
        let at = session.next_wakeup_us();
        let lanes = [up.next_at(), down.next_at()].into_iter().flatten().min();
        let wake_us = match (at, lanes) {
            (0, None) => ctx.now_us() + IDLE.as_micros() as u64,
            (0, Some(l)) => l,
            (a, l) => l.map_or(a, |l| l.min(a)),
        };
        let wake = Instant::now() + Duration::from_micros(wake_us.saturating_sub(ctx.now_us()));
        tokio::select! {
            _ = stop.wait_for(|s| *s) => break Outcome::Stopped,
            m = next_binary(&mut ws) => {
                let Some(m) = m else {
                    break if ended { Outcome::Ended } else { Outcome::Disconnected(Lost::Closed) };
                };
                stats.bytes_in += m.len() as u64;
                if em.is_on() {
                    down.send(ctx.now_us(), m);
                } else {
                    arrived.push(m);
                }
            }
            _ = tokio::time::sleep_until(wake) => {
                let now = ctx.now_us();
                if matches!(session.state(), ClientState::Running | ClientState::Resyncing) {
                    if at != 0 && now >= at {
                        session.advance(now, inputs.next());
                        moved.update(session.stats().predicted_tick, now);
                    }
                } else if joined.is_none() && opened.elapsed() > CONNECT_TIMEOUT {
                    break Outcome::Disconnected(Lost::NoWelcome);
                }
            }
        }
        let now = ctx.now_us();
        while let Some(m) = down.due(now) {
            arrived.push(m);
        }
        for m in arrived.drain(..) {
            match peek_tag(&m) {
                Ok(MsgTag::Welcome) => {
                    if let Ok(w) = decode_control::<Welcome>(&m) {
                        if w.world_cfg != ctx.args.scenario.mode {
                            break 'session Outcome::WrongMode;
                        }
                        joined.get_or_insert(now);
                    }
                }
                Ok(MsgTag::Relay | MsgTag::StateDelta) => {
                    if last_frame_us != 0 {
                        stats
                            .frame_gap_us
                            .saturating_record(now.saturating_sub(last_frame_us).max(1));
                    }
                    last_frame_us = now;
                    stats.frames += 1;
                }
                Ok(MsgTag::Pong) => {
                    if let Ok(p) = decode_control::<rb_sim_netcode::Pong>(&m) {
                        let rtt = (now as u32).wrapping_sub(p.client_us);
                        stats.rtt_us.saturating_record(u64::from(rtt).max(1));
                    }
                }
                _ => {}
            }
            let result = session.on_message(&m, now);
            if result.is_err() {
                stats.decode_errors += 1;
            }
            ended |= session.stats().ended != 0;
            // State sync has no hashes: a jump of the newest snapshot tick is a gap.
            if session.replica().is_some() && matches!(peek_tag(&m), Ok(MsgTag::StateDelta)) {
                let tick = session.confirmed_tick();
                if let Some(last) = last_tick {
                    stats.tick_gaps += u64::from(tick.saturating_sub(last + 1));
                }
                last_tick = Some(tick);
            }
        }
        let mut sent = true;
        let mut fed = false;
        for f in drain(&mut session, stats) {
            if em.is_on() {
                up.send(now, f);
            } else {
                sent &= ws.feed(Message::Binary(f)).await.is_ok();
                fed = true;
            }
        }
        while let Some(f) = up.due(now) {
            sent &= ws.feed(Message::Binary(f)).await.is_ok();
            fed = true;
        }
        if fed {
            sent &= ws.flush().await.is_ok();
        }
        if let ClientState::Closed(cause) = *session.state() {
            break match cause {
                CloseCause::Rejected(code) => Outcome::Rejected(code),
                _ if ended => Outcome::Ended,
                _ => {
                    eprintln!("loadbot: verify bot {seat:?} closed: {cause:?}");
                    Outcome::Disconnected(Lost::Session)
                }
            };
        }
        if !sent {
            break if ended {
                Outcome::Ended
            } else {
                Outcome::Disconnected(Lost::Send)
            };
        }
    };
    let n = session.stats();
    let v = &mut stats.client;
    v.stalls += u64::from(n.stalls);
    v.rollbacks += u64::from(n.rollbacks);
    v.rollback_ticks += u64::from(n.rollback_ticks);
    v.max_depth = v.max_depth.max(n.max_depth);
    v.snaps += u64::from(n.snaps);
    v.frozen_us += moved.frozen_us;
    v.freezes += moved.freezes;
    v.input_delay = v.input_delay.max(n.input_delay);
    v.window = v.window.max(n.window);
    // Summed over matches (`--rematch`).
    stats.resyncs += u64::from(session.stats().resyncs);
    if let Some(at) = joined {
        let us = ctx.now_us().saturating_sub(at);
        stats.joined_us += us;
        stats.client.joined_us += us;
    }
    // Read until the server's close, like the light bots (`bot::play`).
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = ws.close(None).await;
        while next_binary(&mut ws).await.is_some() {}
    })
    .await;
    outcome
}
