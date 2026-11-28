//! T6 (`docs/specs/server.md` §10): the whole node in process (dev directory, one shard) on free
//! ports, played by tokio-tungstenite clients running the real `ClientSession`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use rb_game_app::adapters::{DevDirectory, NoopReplayStore, TicketJoinVerifier};
use rb_game_host::{HostConfig, MatchResultSink, PortError, Providers, Runtimes};
use rb_game_net::{SessionConfig, WsConfig};
use rb_game_room::{MatchResult, RoomDefaults};
use rb_game_shard::ShardConfig;
use rb_game_ticket::{JoinClaims, TICKET_EXPIRY_MS, TicketSigner, TicketVerifier};
use rb_sim_netcode::client::{ClientConfig, ClientSession, ClientState, CloseCause};
use rb_sim_netcode::{
    Hello, InputFrame, Kick, KickReason, MsgTag, NET_PROTO_VERSION, Reject, RejectCode,
    ResyncReason, ResyncRequest, decode_control, encode_control, net_fingerprint, peek_tag,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

const SERVER: &str = "test-node";
const ARENA8: u16 = 1;

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn free_addr() -> SocketAddr {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap()
}

#[derive(Default)]
struct Results(Mutex<Vec<MatchResult>>);

#[async_trait::async_trait]
impl MatchResultSink for Results {
    async fn record(&self, r: &MatchResult) -> Result<(), PortError> {
        self.0.lock().unwrap().push(*r);
        Ok(())
    }
}

struct Node {
    ws: String,
    admin: SocketAddr,
    signer: TicketSigner,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Node {
    fn start(mode: u16, session: SessionConfig) -> Self {
        Self::start_with(mode, session, |_| {})
    }

    fn start_with(mode: u16, session: SessionConfig, tweak: impl FnOnce(&mut HostConfig)) -> Self {
        let signer = TicketSigner::from_seed(1, &[7u8; 32]);
        let verifier = TicketVerifier::new(SERVER, &[(1, signer.public_key())]).unwrap();
        let ws_addr = free_addr();
        let admin = free_addr();
        let results: Arc<dyn MatchResultSink> = Arc::new(Results::default());
        let providers = Providers {
            verifier: Arc::new(TicketJoinVerifier(verifier)),
            directory: Arc::new(DevDirectory {
                server_id: SERVER.to_owned(),
                mode,
            }),
            results,
            replays: Arc::new(NoopReplayStore),
            unix_ms: Arc::new(unix_ms),
        };
        let mut cfg = HostConfig {
            server_id: SERVER.to_owned(),
            region: "local".to_owned(),
            public_url: format!("ws://{ws_addr}/play"),
            ws: WsConfig::new(ws_addr),
            session,
            admin_bind: admin,
            shards: vec![ShardConfig::new(0)],
            modes: rb_game_app::modes::MODES,
            room_defaults: RoomDefaults::default(),
            drain_grace: Duration::from_secs(1),
            debug: None,
        };
        tweak(&mut cfg);
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let h = rt.handle().clone();
            rt.block_on(rb_game_host::run(
                cfg,
                providers,
                Runtimes {
                    io: h.clone(),
                    side: h,
                },
                async {
                    let _ = stop_rx.await;
                },
            ))
            .unwrap();
        });
        let node = Self {
            ws: format!("ws://{ws_addr}/play"),
            admin,
            signer,
            stop: Some(stop_tx),
            thread: Some(thread),
        };
        // Up when the admin port answers.
        let until = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(admin).is_err() {
            assert!(Instant::now() < until, "node did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        node
    }

    fn ticket(&self, room: u8, slot: u8, server: &str, exp: u64) -> Vec<u8> {
        let mut match_id = [0u8; 16];
        match_id[0] = room;
        match_id[15] = 0x7E;
        let mut user_id = match_id;
        user_id[1] = slot + 1;
        let claims = JoinClaims {
            match_id,
            user_id,
            slot,
            exp_unix_ms: exp,
        };
        self.signer
            .sign(&claims, server, u64::from(room) << 8 | u64::from(slot))
    }

    fn good_ticket(&self, room: u8, slot: u8) -> Vec<u8> {
        self.ticket(room, slot, SERVER, unix_ms() + TICKET_EXPIRY_MS)
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn http_get(addr: SocketAddr, path: &str) -> String {
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out
}

fn metric(text: &str, name: &str) -> u64 {
    text.lines()
        .filter(|l| l.starts_with(name) && !l.starts_with('#'))
        .filter_map(|l| l.rsplit(' ').next()?.parse::<f64>().ok())
        .map(|v| v as u64)
        .sum()
}

fn hello(ticket: &[u8], proto: u16, fingerprint: u64) -> Bytes {
    let mut buf = vec![0u8; MsgTag::Hello.max_size()];
    let n = encode_control(
        &Hello {
            proto,
            fingerprint,
            ticket,
            resume_tick: None,
            build: 0,
        },
        &mut buf,
    )
    .unwrap();
    buf.truncate(n);
    Bytes::from(buf)
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

async fn open(url: &str) -> Ws {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

/// The first binary message, or None at close.
async fn next_binary<S>(ws: &mut S, within: Duration) -> Option<Bytes>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    tokio::time::timeout(within, async {
        loop {
            match ws.next().await?.ok()? {
                Message::Binary(b) => return Some(b),
                Message::Close(_) => return None,
                _ => {}
            }
        }
    })
    .await
    .ok()
    .flatten()
}

async fn rejected(node: &Node, msg: Bytes) -> RejectCode {
    let mut ws = open(&node.ws).await;
    ws.send(Message::Binary(msg)).await.unwrap();
    let m = next_binary(&mut ws, Duration::from_secs(5))
        .await
        .expect("a Reject before close");
    decode_control::<Reject>(&m).expect("Reject").code
}

/// Splits `[len u16][msg]…`.
fn drain(session: &mut ClientSession, desyncs: &mut u32) -> Vec<Bytes> {
    let mut out = Vec::new();
    let mut rest = session.outgoing();
    while let [a, b, tail @ ..] = rest {
        let len = usize::from(u16::from_le_bytes([*a, *b]));
        let Some((msg, next)) = tail.split_at_checked(len) else {
            break;
        };
        if let Ok(r) = decode_control::<ResyncRequest>(msg)
            && r.reason == ResyncReason::Desync
        {
            *desyncs += 1;
        }
        out.push(Bytes::copy_from_slice(msg));
        rest = next;
    }
    session.clear_outgoing();
    out
}

#[derive(Debug)]
struct Played {
    confirmed: u32,
    resyncs: u32,
    desyncs: u32,
    rollbacks: u32,
    state: ClientState,
}

/// Plays until the confirmed tick reaches `ticks` past the join tick.
async fn play(url: String, ticket: Vec<u8>, seed: u64, ticks: u32) -> Played {
    let epoch = Instant::now();
    let now_us = || epoch.elapsed().as_micros() as u64;
    let mut session = ClientSession::new(ClientConfig::default());
    session.hello(&ticket, net_fingerprint(), now_us());
    let mut desyncs = 0;
    let mut ws = open(&url).await;
    for m in drain(&mut session, &mut desyncs) {
        ws.send(Message::Binary(m)).await.unwrap();
    }
    let mut rng = seed | 1;
    let mut start = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let wake = match session.next_wakeup_us() {
            0 => tokio::time::Instant::now() + Duration::from_millis(5),
            at => tokio::time::Instant::now() + Duration::from_micros(at.saturating_sub(now_us())),
        };
        tokio::select! {
            m = ws.next() => match m {
                Some(Ok(Message::Binary(b))) => {
                    let _ = session.on_message(&b, now_us());
                }
                Some(Ok(_)) => {}
                _ => break,
            },
            _ = tokio::time::sleep_until(wake) => {
                if matches!(session.state(), ClientState::Running | ClientState::Resyncing) {
                    rng ^= rng << 13;
                    rng ^= rng >> 7;
                    rng ^= rng << 17;
                    let input = InputFrame {
                        buttons: (rng & 1) as u16,
                        move_x: (rng >> 16) as i16,
                        move_y: (rng >> 32) as i16,
                        aim: (rng >> 48) as u16,
                    };
                    session.advance(now_us(), input);
                }
            }
        }
        for m in drain(&mut session, &mut desyncs) {
            if ws.send(Message::Binary(m)).await.is_err() {
                break;
            }
        }
        if matches!(session.state(), ClientState::Closed(_)) {
            break;
        }
        let c = session.confirmed_tick();
        if matches!(session.state(), ClientState::Running) {
            let s = *start.get_or_insert(c);
            if c >= s + ticks {
                break;
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "play timed out");
    }
    let s = *session.stats();
    let _ = ws.close(None).await;
    Played {
        confirmed: session.confirmed_tick() - start.unwrap_or(0),
        resyncs: s.resyncs,
        desyncs,
        rollbacks: s.rollbacks,
        state: *session.state(),
    }
}

#[test]
fn two_clients_play_600_ticks_without_a_desync() {
    let node = Node::start(ARENA8, SessionConfig::default());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let a = tokio::spawn(play(node.ws.clone(), node.good_ticket(1, 0), 11, 600));
        let b = tokio::spawn(play(node.ws.clone(), node.good_ticket(1, 1), 22, 600));
        let (a, b) = (a.await.unwrap(), b.await.unwrap());
        println!("a {a:?}\nb {b:?}");
        for p in [&a, &b] {
            assert!(p.confirmed >= 600, "{p:?}");
            // The server sends its state hash every 30 ticks: 20+ checks, none failed.
            assert_eq!(p.desyncs, 0, "{p:?}");
            assert_eq!(p.resyncs, 0, "{p:?}");
            assert_eq!(p.state, ClientState::Running, "{p:?}");
        }
        assert!(
            a.rollbacks + b.rollbacks > 0,
            "two players with input never rolled back"
        );

        let m = http_get(node.admin, "/metrics").await;
        assert!(m.starts_with("HTTP/1.1 200"), "{m}");
        // Shard sets arrive once a second: the last second may be missing.
        assert!(metric(&m, "game_ticks_total") >= 480, "{m}");
        assert_eq!(metric(&m, "game_room_panics_total"), 0);
        let h = http_get(node.admin, "/healthz").await;
        assert!(h.starts_with("HTTP/1.1 200") && h.ends_with("ok\n"), "{h}");
    });
}

#[test]
fn bad_hellos_are_rejected_with_their_code() {
    let node = Node::start(ARENA8, SessionConfig::default());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fp = net_fingerprint();
        let good = node.good_ticket(2, 0);
        let cases: [(&str, Bytes, RejectCode); 6] = [
            (
                "proto",
                hello(&good, NET_PROTO_VERSION + 1, fp),
                RejectCode::ProtoMismatch,
            ),
            (
                "fingerprint",
                hello(&good, NET_PROTO_VERSION, fp ^ 1),
                RejectCode::FingerprintMismatch,
            ),
            (
                "garbage",
                hello(&[1, 2, 3], NET_PROTO_VERSION, fp),
                RejectCode::BadTicket,
            ),
            (
                "expired",
                hello(
                    &node.ticket(2, 0, SERVER, unix_ms() - 1),
                    NET_PROTO_VERSION,
                    fp,
                ),
                RejectCode::TicketExpired,
            ),
            (
                "server",
                hello(
                    &node.ticket(2, 0, "other-node", unix_ms() + TICKET_EXPIRY_MS),
                    NET_PROTO_VERSION,
                    fp,
                ),
                RejectCode::WrongServer,
            ),
            (
                "slot",
                hello(
                    &node.ticket(2, 9, SERVER, unix_ms() + TICKET_EXPIRY_MS),
                    NET_PROTO_VERSION,
                    fp,
                ),
                RejectCode::BadTicket,
            ),
        ];
        let mut got = Vec::new();
        for (name, msg, want) in cases {
            let code = rejected(&node, msg).await;
            got.push((name, code, want));
        }
        println!("{got:?}");
        for (name, code, want) in got {
            assert_eq!(code, want, "{name}");
        }

        // Not a Hello at all: a text frame closes the socket without a Welcome.
        let mut ws = open(&node.ws).await;
        ws.send(Message::Text("hi".into())).await.unwrap();
        assert!(
            next_binary(&mut ws, Duration::from_secs(5))
                .await
                .is_none_or(|m| {
                    decode_control::<Reject>(&m).is_ok() || decode_control::<Kick>(&m).is_ok()
                })
        );

        // A good Hello after all that still plays.
        let p = play(node.ws.clone(), node.good_ticket(3, 0), 5, 60).await;
        assert!(p.confirmed >= 60, "{p:?}");
    });
}

#[test]
fn a_reader_that_stops_reading_is_dropped() {
    // This reader sends nothing after its Hello: a long idle timeout, so only the outbound side
    // can drop it.
    let session = SessionConfig {
        idle_timeout: Duration::from_secs(120),
        ..SessionConfig::default()
    };
    let node = Node::start(ARENA8, session);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        // A tiny receive window, so the server's writes back up quickly.
        let sock = TcpSocket::new_v4().unwrap();
        sock.set_recv_buffer_size(1024).unwrap();
        let addr: SocketAddr = node.ws["ws://".len()..node.ws.len() - "/play".len()]
            .parse()
            .unwrap();
        let tcp = sock.connect(addr).await.unwrap();
        let cfg = WebSocketConfig::default().read_buffer_size(1024);
        let (mut ws, _) =
            tokio_tungstenite::client_async_with_config(node.ws.as_str(), tcp, Some(cfg))
                .await
                .unwrap();
        ws.send(Message::Binary(hello(
            &node.good_ticket(4, 0),
            NET_PROTO_VERSION,
            net_fingerprint(),
        )))
        .await
        .unwrap();
        // A second player keeps the room busy and is never slow.
        let other = tokio::spawn(play(node.ws.clone(), node.good_ticket(4, 1), 9, 1_500));

        let t0 = Instant::now();
        let mut kicks = 0;
        let mut players = 2;
        while t0.elapsed() < Duration::from_secs(90) {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let m = http_get(node.admin, "/metrics").await;
            kicks = metric(&m, "game_kicks_total");
            players = metric(&m, "game_players");
            if players <= 1 && t0.elapsed() > Duration::from_secs(1) {
                break;
            }
        }
        let dropped_after = t0.elapsed();
        // What the slow socket still holds: frames, then maybe a Kick.
        let mut kick = None;
        while let Some(m) = next_binary(&mut ws, Duration::from_secs(3)).await {
            if let Ok(k) = decode_control::<Kick>(&m) {
                kick = Some(k.reason);
            }
        }
        let other = other.await.unwrap();
        println!(
            "slow reader dropped after {dropped_after:?}: kicks {kicks}, kick seen {kick:?}, other {other:?}"
        );
        // Measured: the writer's 2 s `write_timeout` closes the stalled socket before the room's
        // 2 s `kick_after_drop_ticks` fires, so no `Kick{SlowConsumer}` is counted (docs/decisions.md).
        assert!(players <= 1, "the slow reader was never dropped");
        assert!(
            kicks >= 1 || kick.is_none(),
            "a kick frame without a counted kick"
        );
        if kick.is_some() {
            assert_eq!(kick, Some(KickReason::SlowConsumer));
        }
        // The other player was not held back.
        assert!(other.confirmed >= 1_500, "{other:?}");
        assert_eq!(other.resyncs, 0, "{other:?}");
        assert!(
            !matches!(other.state, ClientState::Closed(CloseCause::Kicked(_))),
            "{other:?}"
        );
    });
}

#[test]
fn a_full_node_answers_busy_and_a_draining_node_draining() {
    let mut node = Node::start_with(ARENA8, SessionConfig::default(), |c| {
        c.shards[0].max_rooms = 1;
        c.drain_grace = Duration::from_secs(4);
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    let fp = net_fingerprint();
    let url = node.ws.clone();
    // Room 5 takes the only room slot.
    let player = rt.spawn(play(url.clone(), node.good_ticket(5, 0), 3, 100_000));
    rt.block_on(async {
        let until = Instant::now() + Duration::from_secs(10);
        while metric(&http_get(node.admin, "/metrics").await, "game_rooms") < 1 {
            assert!(Instant::now() < until, "room 5 never started");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let code = rejected(&node, hello(&node.good_ticket(6, 0), NET_PROTO_VERSION, fp)).await;
        assert_eq!(code, RejectCode::Busy);
    });
    let busy_ticket = node.good_ticket(7, 0);
    // Shutdown starts the drain; room 5 keeps the node in it for `drain_grace`.
    let stop = node.stop.take().unwrap();
    let _ = stop.send(());
    rt.block_on(async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let code = rejected(&node, hello(&busy_ticket, NET_PROTO_VERSION, fp)).await;
        assert_eq!(code, RejectCode::Draining);
        let r = http_get(node.admin, "/readyz").await;
        assert!(!r.starts_with("HTTP/1.1 200"), "{r}");
        // At the end of the grace the player is told the server shuts down.
        let p = tokio::time::timeout(Duration::from_secs(15), player)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            p.state,
            ClientState::Closed(CloseCause::Kicked(KickReason::ServerShutdown)),
            "{p:?}"
        );
    });
    node.stop();
}

#[test]
fn bad_frames_are_kicked_and_floods_are_rate_limited() {
    let node = Node::start(ARENA8, SessionConfig::default());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fp = net_fingerprint();
        let joined = |room: u8| {
            let node = &node;
            async move {
                let mut ws = open(&node.ws).await;
                ws.send(Message::Binary(hello(
                    &node.good_ticket(room, 0),
                    NET_PROTO_VERSION,
                    fp,
                )))
                .await
                .unwrap();
                ws
            }
        };
        let last_kick = |mut ws: Ws| async move {
            let mut kick = None;
            while let Some(m) = next_binary(&mut ws, Duration::from_secs(5)).await {
                if matches!(peek_tag(&m), Ok(MsgTag::Kick)) {
                    kick = decode_control::<Kick>(&m).ok().map(|k| k.reason);
                }
            }
            kick
        };

        // A second Hello in a running session is a protocol error.
        let mut ws = joined(8).await;
        ws.send(Message::Binary(hello(
            &node.good_ticket(8, 0),
            NET_PROTO_VERSION,
            fp,
        )))
        .await
        .unwrap();
        assert_eq!(last_kick(ws).await, Some(KickReason::Protocol));

        // An unknown tag.
        let mut ws = joined(9).await;
        ws.send(Message::Binary(Bytes::from_static(&[0xEE, 1, 2, 3])))
            .await
            .unwrap();
        assert_eq!(last_kick(ws).await, Some(KickReason::Protocol));

        // Over `WsConfig.max_message` (1 KiB): tungstenite refuses it, the socket closes.
        let mut ws = joined(10).await;
        let _ = ws.send(Message::Binary(Bytes::from(vec![0u8; 4096]))).await;
        let k = last_kick(ws).await;
        assert!(matches!(k, None | Some(KickReason::Protocol)), "{k:?}");

        // A ping flood: the control bucket (10/s, burst 10) answers about ten and drops the rest
        // without closing (the spec's "rate limit → kick" is a silent drop here; see decisions).
        let mut ws = joined(11).await;
        let mut buf = vec![0u8; MsgTag::Ping.max_size()];
        for i in 0..200u32 {
            let n = encode_control(&rb_sim_netcode::Ping { client_us: i }, &mut buf).unwrap();
            ws.feed(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
                .await
                .unwrap();
        }
        ws.flush().await.unwrap();
        let t0 = Instant::now();
        let mut pongs = 0;
        while t0.elapsed() < Duration::from_millis(800) {
            match next_binary(&mut ws, Duration::from_millis(200)).await {
                Some(m) if matches!(peek_tag(&m), Ok(MsgTag::Pong)) => pongs += 1,
                Some(_) => {}
                None => {}
            }
        }
        println!("pongs for 200 pings: {pongs}");
        assert!((5..=25).contains(&pongs), "{pongs}");
        // Still open: a ping after the bucket refills is answered.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let n = encode_control(&rb_sim_netcode::Ping { client_us: 9_999 }, &mut buf).unwrap();
        ws.send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
            .await
            .unwrap();
        let mut answered = false;
        let t1 = Instant::now();
        while !answered && t1.elapsed() < Duration::from_secs(2) {
            if let Some(m) = next_binary(&mut ws, Duration::from_millis(200)).await
                && let Ok(p) = decode_control::<rb_sim_netcode::Pong>(&m)
            {
                answered = p.client_us == 9_999;
            }
        }
        assert!(answered);
    });
}
