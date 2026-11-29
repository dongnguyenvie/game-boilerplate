//! The pump (`spawn_blocking`: crossbeam → tokio) and the dispatcher on the side runtime.

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use rb_game_room::{MatchResult, Room, RoomEffect, RoomJoinError};
use rb_game_shard::{Effect, ShardMetrics};
use rb_sim_netcode::{Reject, RejectCode, encode_control};
use tokio::sync::mpsc;

use crate::state::HostState;

pub(crate) enum Pumped {
    Effect(Box<Effect>),
    Metrics(Box<ShardMetrics>),
}

/// Blocks on the shard queues and forwards to the dispatcher. Ends when every shard is gone.
pub(crate) fn pump(
    effects: Receiver<Effect>,
    metrics: Receiver<Box<ShardMetrics>>,
    out: mpsc::Sender<Pumped>,
) {
    let mut metrics_open = true;
    loop {
        let item = if metrics_open {
            crossbeam_channel::select! {
                recv(effects) -> e => match e {
                    Ok(e) => Pumped::Effect(Box::new(e)),
                    Err(_) => return,
                },
                recv(metrics) -> m => match m {
                    Ok(m) => Pumped::Metrics(m),
                    Err(_) => {
                        metrics_open = false;
                        continue;
                    }
                },
            }
        } else {
            match effects.recv() {
                Ok(e) => Pumped::Effect(Box::new(e)),
                Err(_) => return,
            }
        };
        if out.blocking_send(item).is_err() {
            return;
        }
    }
}

pub(crate) async fn dispatch(
    host: Arc<HostState>,
    mut rx: mpsc::Receiver<Pumped>,
    empty: Vec<Sender<Box<ShardMetrics>>>,
) {
    while let Some(item) = rx.recv().await {
        match item {
            Pumped::Metrics(mut m) => {
                host.metrics.merge(&mut m);
                let shard = usize::from(m.shard);
                if let Some(tx) = empty.get(shard) {
                    let _ = tx.try_send(m);
                }
            }
            Pumped::Effect(e) => handle(&host, *e),
        }
    }
}

fn handle(host: &Arc<HostState>, e: Effect) {
    match e {
        Effect::RoomStarted { shard, match_id } => {
            tracing::info!(shard, match_id = %match_id, "room started");
        }
        Effect::Room {
            effect, match_id, ..
        } => match effect {
            RoomEffect::MatchEnded(r) => {
                tracing::info!(match_id = %match_id, aborted = r.aborted, winner = ?r.winner, "match ended");
                host.open_rooms.ended(match_id);
                record(host.clone(), r);
            }
            RoomEffect::Seats(seats) => host.open_rooms.seats(match_id, seats),
            RoomEffect::Desync { slot, tick } => {
                tracing::warn!(match_id = %match_id, slot, tick, "client desync");
            }
            RoomEffect::Started
            | RoomEffect::PlayerConnected(_)
            | RoomEffect::PlayerDisconnected(_) => {
                tracing::debug!(match_id = %match_id, ?effect, "room effect");
            }
        },
        Effect::RoomClosed { room, .. } => {
            host.open_rooms.closed(room.match_id());
            host.router.closed(room.match_id());
            drop(room);
        }
        Effect::RoomFailed {
            shard,
            match_id,
            tick,
            room,
            panic,
        } => {
            let msg = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "non-string panic".to_owned());
            tracing::error!(shard, match_id = %match_id, tick, panic = %msg, "room panicked");
            host.open_rooms.closed(match_id);
            host.router.closed(match_id);
            record(host.clone(), aborted_result(&room, tick));
            drop(room);
        }
        Effect::DropSession(parts) => drop(parts),
        Effect::Desync(d) => {
            tracing::warn!(match_id = %d.match_id, slot = d.slot, tick = d.tick, bytes = d.state.len(), "desync state kept for /debug/desyncs");
            host.desyncs.push(d);
        }
        Effect::JoinFailed { why, mut req, .. } => {
            let code = match why {
                RoomJoinError::Closed => RejectCode::MatchEnded,
                RoomJoinError::BadSlot | RoomJoinError::NotInRoster => RejectCode::BadTicket,
            };
            host.metrics.reject(code);
            let mut buf = [0u8; 16];
            if let Ok(n) = encode_control(
                &Reject {
                    code,
                    retry_after_ms: 0,
                },
                &mut buf,
            ) {
                let _ = req
                    .outbox
                    .try_send(bytes::Bytes::copy_from_slice(&buf[..n]));
            }
            drop(req);
        }
        Effect::Stopped { shard } => tracing::info!(shard, "shard stopped"),
    }
}

fn aborted_result(room: &Room, tick: u32) -> MatchResult {
    let cfg = room.config();
    MatchResult {
        match_id: cfg.match_id,
        mode: cfg.mode.id,
        end_tick: tick,
        aborted: true,
        winner: None,
        scores: [0; 8],
        roster: cfg.roster,
    }
}

/// At-least-once: retried with backoff (100 ms → 5 s) while the process runs.
fn record(host: Arc<HostState>, r: MatchResult) {
    tokio::spawn(async move {
        let mut wait = Duration::from_millis(100);
        loop {
            match host.providers.results.record(&r).await {
                Ok(()) => return,
                Err(e) => {
                    tracing::warn!(error = %e, match_id = %r.match_id, "match result not recorded, retrying");
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(Duration::from_secs(5));
                }
            }
        }
    });
}
