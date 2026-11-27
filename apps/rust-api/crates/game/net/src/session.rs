//! `serve` and the per-connection reader and writer tasks (§5.5).

use std::sync::Arc;
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use rb_sim_netcode::{
    Control, Inbound, Kick, KickReason, MsgTag, Pong, ResyncRequest, TickTimeline, decode_control,
    decode_input, encode_control, peek_tag,
};
use tokio::sync::{mpsc, watch};

use crate::admission::{Admission, Admitted, CloseReason};
use crate::limits::{SessionConfig, TokenBucket};
use crate::transport::{ConnRx, ConnTx, Connection, Listener, NetError};

/// Control frames (Pong, Kick) waiting for the writer.
const CTRL_DEPTH: usize = 8;
/// Frames fed after the first one before a flush.
const WRITE_BATCH: usize = 8;

/// Accepts connections until `shutdown` turns true; each gets a reader and a writer task on
/// the current runtime.
pub async fn serve<L: Listener, A: Admission>(
    mut listener: L,
    adm: Arc<A>,
    cfg: SessionConfig,
    epoch: Instant,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            c = listener.accept() => match c {
                Ok(conn) => {
                    let adm = adm.clone();
                    tokio::spawn(run_session(conn, adm, cfg, epoch, shutdown.clone()));
                }
                Err(e) => tracing::warn!(error = %e, "accept failed"),
            }
        }
    }
}

fn now_us(epoch: Instant) -> u64 {
    epoch.elapsed().as_micros() as u64
}

fn control_frame<T: Control + serde::Serialize>(msg: &T) -> Option<Bytes> {
    let mut buf = vec![0u8; T::TAG.max_size()];
    let n = encode_control(msg, &mut buf).ok()?;
    buf.truncate(n);
    Some(Bytes::from(buf))
}

/// Room for this many Pongs before `pong_frame` takes a new buffer.
const PONG_BUF: usize = 512;

/// `control_frame` into a reused buffer (the 4 Hz Pong per client): `reserve` takes the
/// storage back once the frames split off it are written and dropped, so a session's Pongs
/// allocate once in steady state.
fn pong_frame(msg: &Pong, buf: &mut BytesMut) -> Option<Bytes> {
    let max = Pong::TAG.max_size();
    buf.reserve(max);
    buf.resize(max, 0);
    let n = encode_control(msg, &mut buf[..]).ok()?;
    buf.truncate(n);
    Some(buf.split().freeze())
}

async fn send_and_close<T: ConnTx>(
    mut tx: T,
    frame: Option<Bytes>,
    code: u16,
    reason: &'static str,
) {
    if let Some(f) = frame {
        let _ = tx.feed(f).await;
        let _ = tx.flush().await;
    }
    tx.close(code, reason).await;
}

/// One connection: Hello → admission → reader loop here, writer in its own task.
async fn run_session<C: Connection, A: Admission>(
    conn: C,
    adm: Arc<A>,
    cfg: SessionConfig,
    epoch: Instant,
    shutdown: watch::Receiver<bool>,
) {
    let peer = conn.peer();
    let (tx, mut rx) = conn.split();

    // Hello.
    let hello = match tokio::time::timeout(cfg.hello_timeout, rx.recv()).await {
        Ok(Ok(Some(m))) => m,
        _ => {
            tx.close(1008, "no hello").await;
            return;
        }
    };
    if hello.len() > MsgTag::Hello.max_size() || peek_tag(&hello).ok() != Some(MsgTag::Hello) {
        tx.close(1002, "expected hello").await;
        return;
    }
    let admitted = match adm.admit(&hello, peer).await {
        Ok(a) => a,
        Err(r) => {
            adm.rejected(&r);
            send_and_close(tx, control_frame(&r), 1008, "rejected").await;
            return;
        }
    };
    let Admitted {
        session,
        input,
        outbox,
        timeline,
    } = admitted;

    let (ctrl_tx, ctrl_rx) = mpsc::channel::<Bytes>(CTRL_DEPTH);
    let writer = tokio::spawn(writer(tx, ctrl_rx, outbox, cfg, shutdown));
    let why = reader(&mut rx, input, &ctrl_tx, &timeline, cfg, epoch).await;
    // Dropping the producer (inside `reader`) tells the room; the ctrl sender lets the writer
    // finish what is queued.
    drop(ctrl_tx);
    let why = match writer.await {
        Ok(Some(w)) if why == CloseReason::ClientLeft => w,
        _ => why,
    };
    adm.closed(session, why);
}

/// The reader loop. Returns why it ended; the input producer is dropped on return.
async fn reader<R: ConnRx>(
    rx: &mut R,
    mut input: rtrb::Producer<Inbound>,
    ctrl: &mpsc::Sender<Bytes>,
    timeline: &TickTimeline,
    cfg: SessionConfig,
    epoch: Instant,
) -> CloseReason {
    let start = now_us(epoch);
    let mut input_rate = TokenBucket::new(cfg.input_rate, start);
    let mut ctrl_rate = TokenBucket::new(cfg.ctrl_rate, start);
    let mut pong_buf = BytesMut::with_capacity(PONG_BUF);
    let protocol = |ctrl: &mpsc::Sender<Bytes>| {
        if let Some(f) = control_frame(&Kick {
            reason: KickReason::Protocol,
        }) {
            let _ = ctrl.try_send(f);
        }
        CloseReason::Protocol
    };
    loop {
        let msg = tokio::select! {
            m = tokio::time::timeout(cfg.idle_timeout, rx.recv()) => m,
            // The writer ended (room closed the outbox, write error): stop reading.
            _ = ctrl.closed() => return CloseReason::RoomClosed,
        };
        let msg = match msg {
            Err(_) => return CloseReason::Idle,
            Ok(Ok(Some(m))) => m,
            Ok(Ok(None)) => return CloseReason::ClientLeft,
            Ok(Err(NetError::Protocol(_))) => return protocol(ctrl),
            Ok(Err(_)) => return CloseReason::Io,
        };
        let now = now_us(epoch);
        let Ok(tag) = peek_tag(&msg) else {
            return protocol(ctrl);
        };
        if msg.len() > tag.max_size() {
            return protocol(ctrl);
        }
        match tag {
            MsgTag::Input => {
                if !input_rate.take(now) {
                    continue;
                }
                let Ok(p) = decode_input(&msg, now) else {
                    return protocol(ctrl);
                };
                // D3: a full ring drops the newest input.
                let _ = input.push(Inbound::Input(p));
            }
            MsgTag::Ping => {
                if !ctrl_rate.take(now) {
                    continue;
                }
                let Ok(ping) = decode_control::<rb_sim_netcode::Ping>(&msg) else {
                    return protocol(ctrl);
                };
                let pong = Pong {
                    client_us: ping.client_us,
                    server_tick_q8: timeline.tick_q8_at(now),
                };
                if let Some(f) = pong_frame(&pong, &mut pong_buf) {
                    let _ = ctrl.try_send(f);
                }
            }
            MsgTag::ResyncRequest => {
                if !ctrl_rate.take(now) {
                    continue;
                }
                let Ok(r) = decode_control::<ResyncRequest>(&msg) else {
                    return protocol(ctrl);
                };
                let _ = input.push(Inbound::Resync(r));
            }
            MsgTag::Leave => {
                let _ = input.push(Inbound::Leave);
                return CloseReason::ClientLeft;
            }
            _ => return protocol(ctrl),
        }
    }
}

/// The writer loop. Returns a close reason when it ended on its own.
async fn writer<T: ConnTx>(
    mut tx: T,
    mut ctrl: mpsc::Receiver<Bytes>,
    mut outbox: mpsc::Receiver<Bytes>,
    cfg: SessionConfig,
    mut shutdown: watch::Receiver<bool>,
) -> Option<CloseReason> {
    loop {
        let first = tokio::select! {
            biased;
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    let kick = control_frame(&Kick { reason: KickReason::ServerShutdown });
                    send_and_close(tx, kick, 1001, "shutdown").await;
                    return Some(CloseReason::Shutdown);
                }
                continue;
            }
            c = ctrl.recv() => match c {
                Some(f) => f,
                None => {
                    // The reader ended and its queued frames are written: close.
                    tx.close(1000, "bye").await;
                    return None;
                }
            },
            o = outbox.recv() => match o {
                Some(f) => f,
                None => {
                    // The room dropped the sender: finish control frames, then close.
                    while let Ok(f) = ctrl.try_recv() {
                        let _ = tx.feed(f).await;
                    }
                    let _ = tokio::time::timeout(cfg.write_timeout, tx.flush()).await;
                    tx.close(1000, "room closed").await;
                    return Some(CloseReason::RoomClosed);
                }
            },
        };
        let write = async {
            tx.feed(first).await?;
            for _ in 0..WRITE_BATCH {
                let next = match ctrl.try_recv() {
                    Ok(f) => f,
                    Err(_) => match outbox.try_recv() {
                        Ok(f) => f,
                        Err(_) => break,
                    },
                };
                tx.feed(next).await?;
            }
            tx.flush().await
        };
        match tokio::time::timeout(cfg.write_timeout, write).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                tx.close(1011, "write error").await;
                return Some(CloseReason::Io);
            }
            Err(_) => {
                tx.close(1008, "write timeout").await;
                return Some(CloseReason::WriteTimeout);
            }
        }
    }
}
