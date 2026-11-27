//! T7 (`docs/specs/server.md` §10): the use cases on Postgres (`TEST_DATABASE_URL`, skipped when
//! unset) and the memory cache as the game directory. Each test has its own region, so the
//! queues of parallel tests never meet.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use rb_game_ticket::TicketVerifier;
use rb_game_ticket::directory::{
    MatchSpecDto, OpenRoomDto, ServerStatusDto, match_key, open_room_key, server_key,
};
use rb_infra_cache::Cache;
use rb_infra_cache::memory::MemoryCache;
use rb_kernel_core::FixedClock;
use rb_kernel_db::Db;
use rb_kernel_http::Guards;
use rb_mod_matchmaking::app::{MatchTicket, UseCases};
use rb_mod_matchmaking::domain::{QUEUE_EXPIRY_S, RequestStatus};
use rb_mod_matchmaking::infra::{
    CacheMatchSpecWriter, CacheOpenSeats, CacheServerPicker, Ed25519TicketMinter, PgStore,
};
use uuid::Uuid;

const PROTO: u16 = 1;
const FILL_WAIT: Duration = Duration::from_secs(1);
const SEED: [u8; 32] = [42u8; 32];

struct Rig {
    cases: UseCases,
    cache: Arc<dyn Cache>,
    clock: Arc<FixedClock>,
    region: String,
    servers: Vec<String>,
}

impl Rig {
    async fn new(db: Db, servers: &[&str]) -> Self {
        let cache: Arc<dyn Cache> = Arc::new(MemoryCache::new(10_000));
        let clock = Arc::new(FixedClock::new(Utc::now()));
        let servers: Vec<String> = servers.iter().map(|s| (*s).to_owned()).collect();
        let cases = UseCases::new(
            Arc::new(PgStore),
            Arc::new(CacheServerPicker::new(
                cache.clone(),
                servers.clone(),
                PROTO,
            )),
            Arc::new(CacheMatchSpecWriter(cache.clone())),
            Arc::new(Ed25519TicketMinter::from_seed(3, &SEED)),
            Arc::new(CacheOpenSeats(cache.clone())),
            db,
            clock.clone(),
            Arc::new(Guards::new()),
            false,
            FILL_WAIT,
        );
        let region = format!("t-{}", &Uuid::now_v7().simple().to_string()[20..]);
        Self {
            cases,
            cache,
            clock,
            region,
            servers,
        }
    }

    async fn server(&self, i: usize, rooms: u32, capacity: u32, draining: bool) {
        let id = &self.servers[i];
        let s = ServerStatusDto {
            server_id: id.clone(),
            region: self.region.clone(),
            public_url: format!("ws://{id}.test/play"),
            proto: PROTO,
            rooms,
            capacity,
            players: 0,
            draining,
            updated_unix_ms: 0,
        };
        self.cache
            .set(
                &server_key(id),
                &serde_json::to_vec(&s).unwrap(),
                Duration::from_secs(60),
            )
            .await
            .unwrap();
    }

    async fn enqueue(&self, user: Uuid, mode: &str) -> String {
        self.cases
            .enqueue(&user.to_string(), mode, Some(&self.region))
            .await
            .unwrap()
            .id
            .to_string()
    }

    async fn poll(&self, user: Uuid, id: &str) -> (RequestStatus, Option<MatchTicket>) {
        self.hold(user, id, Duration::ZERO).await
    }

    /// A long poll of up to `wait`.
    async fn hold(
        &self,
        user: Uuid,
        id: &str,
        wait: Duration,
    ) -> (RequestStatus, Option<MatchTicket>) {
        self.cases.poll(&user.to_string(), id, wait).await.unwrap()
    }
}

/// The expiry pass of `run_form_matches` covers every region, and one test moves its clock past
/// `QUEUE_EXPIRY_S`: the tests share one database, so they run one at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn db() -> Option<(Db, tokio::sync::MutexGuard<'static, ()>)> {
    let guard = SERIAL.lock().await;
    Some((rb_kernel_testkit::migrated_db().await?, guard))
}

/// A ticket the game node of `server_id` accepts, and its claims.
fn verify(t: &MatchTicket, server_id: &str) -> rb_game_ticket::JoinClaims {
    let pubkey = rb_game_ticket::TicketSigner::from_seed(3, &SEED).public_key();
    let v = TicketVerifier::new(server_id, &[(3, pubkey)]).unwrap();
    let raw = URL_SAFE_NO_PAD.decode(&t.ticket).unwrap();
    v.verify(&raw, Utc::now().timestamp_millis() as u64)
        .expect("the game verifier accepts the ticket")
}

#[tokio::test]
async fn a_full_duel_forms_and_both_tickets_verify_on_the_game_node() {
    let Some((db, _serial)) = db().await else {
        return;
    };
    let r = Rig::new(db, &["g1"]).await;
    r.server(0, 0, 40, false).await;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let ra = r.enqueue(a, "duel-dev").await;
    assert_eq!(r.poll(a, &ra).await.0, RequestStatus::Queued);
    // The second request fills the duel and forms it inline.
    let rb = r.enqueue(b, "duel-dev").await;
    let (sa, ta) = r.poll(a, &ra).await;
    let (sb, tb) = r.poll(b, &rb).await;
    assert_eq!((sa, sb), (RequestStatus::Matched, RequestStatus::Matched));
    let (ta, tb) = (ta.unwrap(), tb.unwrap());
    assert_eq!(ta.match_id, tb.match_id);
    assert_eq!(ta.server_url, "ws://g1.test/play");
    let mut slots = [ta.slot, tb.slot];
    slots.sort_unstable();
    assert_eq!(slots, [0, 1]);
    for (t, user) in [(&ta, a), (&tb, b)] {
        let c = verify(t, "g1");
        assert_eq!(c.match_id, *t.match_id.as_bytes());
        assert_eq!(c.user_id, *user.as_bytes());
        assert_eq!(c.slot, t.slot);
    }
    // The spec the node reads has the same roster.
    let raw = r
        .cache
        .get(&match_key(&ta.match_id.hyphenated().to_string()))
        .await
        .unwrap()
        .expect("match spec in the directory");
    let spec: MatchSpecDto = serde_json::from_slice(&raw).unwrap();
    assert_eq!(spec.server_id, "g1");
    assert_eq!(spec.mode, 2);
    assert_eq!(spec.roster.len(), 2);
    assert_eq!(spec.bots, 0, "duel is human-only");
    for s in &spec.roster {
        let user = if s.slot == ta.slot { a } else { b };
        assert_eq!(s.user_id, user.hyphenated().to_string());
    }
    // Each poll mints a fresh ticket for the same seat.
    let again = r.poll(a, &ra).await.1.unwrap();
    assert_eq!((again.match_id, again.slot), (ta.match_id, ta.slot));
    // Rejoin: roster members only.
    let mid = ta.match_id.to_string();
    let rj = r.cases.rejoin(&a.to_string(), &mid).await.unwrap();
    assert_eq!(rj.slot, ta.slot);
    let e = r
        .cases
        .rejoin(&Uuid::now_v7().to_string(), &mid)
        .await
        .unwrap_err();
    assert_eq!(e.status(), 409);
    let e = r.cases.rejoin(&a.to_string(), "nope").await.unwrap_err();
    assert_eq!(e.status(), 409);
}

#[tokio::test]
async fn one_queued_request_per_user_and_cancel_rules() {
    let Some((db, _serial)) = db().await else {
        return;
    };
    let r = Rig::new(db, &["g1"]).await;
    let a = Uuid::now_v7();
    let id = r.enqueue(a, "arena8").await;
    let e = r
        .cases
        .enqueue(&a.to_string(), "arena8", Some(&r.region))
        .await
        .unwrap_err();
    assert_eq!(e.status(), 409, "{e:?}");
    // Someone else cannot see or cancel it.
    let other = Uuid::now_v7().to_string();
    assert_eq!(r.cases.cancel(&other, &id).await.unwrap_err().status(), 404);
    let theirs = r.cases.poll(&other, &id, Duration::ZERO).await;
    assert_eq!(theirs.unwrap_err().status(), 404);
    r.cases.cancel(&a.to_string(), &id).await.unwrap();
    let (s, t) = r.poll(a, &id).await;
    assert_eq!(s, RequestStatus::Cancelled);
    assert!(t.is_none());
    assert_eq!(
        r.cases
            .cancel(&a.to_string(), &id)
            .await
            .unwrap_err()
            .status(),
        409
    );
    // Cancelled frees the user to queue again.
    r.enqueue(a, "arena8").await;
    // Unknown mode, bad region.
    assert_eq!(
        r.cases
            .enqueue(&Uuid::now_v7().to_string(), "nope", None)
            .await
            .unwrap_err()
            .status(),
        422
    );
    assert_eq!(
        r.cases
            .enqueue(&Uuid::now_v7().to_string(), "arena8", Some("Bad Region"))
            .await
            .unwrap_err()
            .status(),
        422
    );
}

#[tokio::test]
async fn arena8_forms_after_the_wait_with_bots_and_old_requests_expire() {
    let Some((db, _serial)) = db().await else {
        return;
    };
    let r = Rig::new(db, &["g1"]).await;
    r.server(0, 0, 40, false).await;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let ra = r.enqueue(a, "arena8").await;
    let rb = r.enqueue(b, "arena8").await;
    r.cases.run_form_matches().await.unwrap();
    assert_eq!(r.poll(a, &ra).await.0, RequestStatus::Queued);
    // After the wait the two queued players share one match; bots take the six other slots.
    r.clock.advance(Duration::from_secs(4));
    r.cases.run_form_matches().await.unwrap();
    let (sa, ta) = r.poll(a, &ra).await;
    let (sb, tb) = r.poll(b, &rb).await;
    assert_eq!((sa, sb), (RequestStatus::Matched, RequestStatus::Matched));
    let ta = ta.unwrap();
    assert_eq!(ta.match_id, tb.unwrap().match_id);
    let raw = r
        .cache
        .get(&match_key(&ta.match_id.hyphenated().to_string()))
        .await
        .unwrap()
        .expect("match spec in the directory");
    let spec: MatchSpecDto = serde_json::from_slice(&raw).unwrap();
    assert_eq!(spec.bots, 0b1111_1100);

    // A lone request plays with seven bots after the wait.
    let c = Uuid::now_v7();
    let rc = r.enqueue(c, "arena8").await;
    assert_eq!(r.poll(c, &rc).await.0, RequestStatus::Queued);
    r.clock.advance(Duration::from_secs(4));
    r.cases.run_form_matches().await.unwrap();
    assert_eq!(r.poll(c, &rc).await.0, RequestStatus::Matched);

    // A lone duel request never forms and expires after QUEUE_EXPIRY_S.
    let d = Uuid::now_v7();
    let rd = r.enqueue(d, "duel-dev").await;
    r.clock
        .advance(Duration::from_secs(QUEUE_EXPIRY_S as u64 + 1));
    r.cases.run_form_matches().await.unwrap();
    assert_eq!(r.poll(d, &rd).await.0, RequestStatus::Expired);
}

#[tokio::test]
async fn no_usable_server_keeps_the_queue_and_draining_or_full_servers_are_skipped() {
    let Some((db, _serial)) = db().await else {
        return;
    };
    let r = Rig::new(db, &["g1", "g2", "g3"]).await;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let ra = r.enqueue(a, "duel-dev").await;
    let rb = r.enqueue(b, "duel-dev").await;
    // No status at all.
    assert_eq!(r.poll(a, &ra).await.0, RequestStatus::Queued);
    // Draining and full ones only.
    r.server(0, 0, 40, true).await;
    r.server(1, 40, 40, false).await;
    // The picker reuses its list for 1 s.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    r.cases.run_form_matches().await.unwrap();
    assert_eq!(r.poll(a, &ra).await.0, RequestStatus::Queued);
    // A usable one: the lowest load wins over a busier usable one.
    r.server(2, 1, 40, false).await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    r.cases.run_form_matches().await.unwrap();
    let (sa, ta) = r.poll(a, &ra).await;
    assert_eq!(sa, RequestStatus::Matched);
    let ta = ta.unwrap();
    assert_eq!(ta.server_url, "ws://g3.test/play");
    verify(&ta, "g3");
    assert_eq!(r.poll(b, &rb).await.0, RequestStatus::Matched);
}

/// docs/specs/open-room.md: `open` answers with a ticket at once. Eight concurrent requests share
/// one room on eight different slots (every slot a bot in the spec), the ninth makes a second
/// room, a room the node reports ended is skipped and ended, and rejoin keeps the member's slot.
#[tokio::test]
async fn open_requests_fill_one_room_on_distinct_slots_then_make_another() {
    let Some((db, _serial)) = db().await else {
        return;
    };
    let r = Rig::new(db, &["g1"]).await;
    r.server(0, 0, 40, false).await;
    let users: Vec<Uuid> = (0..9).map(|_| Uuid::now_v7()).collect();
    let open = |u: Uuid| {
        let cases = &r.cases;
        let region = r.region.clone();
        async move {
            cases
                .enqueue(&u.to_string(), "open", Some(&region))
                .await
                .unwrap()
        }
    };
    let first = futures_util::future::join_all(users[..8].iter().map(|u| open(*u))).await;
    let tickets: Vec<MatchTicket> = first.iter().map(|e| e.ticket.clone().unwrap()).collect();
    let room = tickets[0].match_id;
    assert!(tickets.iter().all(|t| t.match_id == room));
    let mut slots: Vec<u8> = tickets.iter().map(|t| t.slot).collect();
    slots.sort_unstable();
    assert_eq!(slots, (0..8).collect::<Vec<u8>>());
    for (e, (t, u)) in first.iter().zip(tickets.iter().zip(&users)) {
        let c = verify(t, "g1");
        assert_eq!((c.slot, c.user_id), (t.slot, *u.as_bytes()));
        let (status, polled) = r.poll(*u, &e.id.to_string()).await;
        assert_eq!(status, RequestStatus::Matched);
        assert_eq!(polled.unwrap().slot, t.slot);
    }
    let raw = r
        .cache
        .get(&match_key(&room.to_string()))
        .await
        .unwrap()
        .unwrap();
    let spec: MatchSpecDto = serde_json::from_slice(&raw).unwrap();
    assert_eq!((spec.mode, spec.bots, spec.roster.len()), (4, 0xFF, 0));

    // Full: the ninth makes a new room.
    let ninth = open(users[8]).await.ticket.unwrap();
    assert_ne!(ninth.match_id, room);
    assert_eq!(ninth.slot, 0);

    // Rejoin keeps the slot.
    let again = r
        .cases
        .rejoin(&users[3].to_string(), &room.to_string())
        .await
        .unwrap();
    assert_eq!(again.slot, tickets[3].slot);

    // The node reports the first room ended: skipped and ended, rejoin refused.
    let ended = serde_json::to_vec(&OpenRoomDto {
        seats: 0xFF,
        ended: true,
        updated_unix_ms: 0,
    })
    .unwrap();
    r.cache
        .set(
            &open_room_key(&room.to_string()),
            &ended,
            Duration::from_secs(6),
        )
        .await
        .unwrap();
    let tenth = open(Uuid::now_v7()).await.ticket.unwrap();
    assert_eq!(tenth.match_id, ninth.match_id);
    assert_eq!(tenth.slot, 1);
    let e = r
        .cases
        .rejoin(&users[3].to_string(), &room.to_string())
        .await
        .unwrap_err();
    assert_eq!(e.status(), 409, "{e:?}");
}

/// The use cases run on a fixed clock, so the waiter sees the fill wait pass only when the test
/// advances it.
#[tokio::test]
async fn a_held_status_request_forms_its_queue_when_the_fill_wait_ends_and_wakes_on_cancel() {
    let Some((db, _serial)) = db().await else {
        return;
    };
    let r = Rig::new(db, &["g1"]).await;
    r.server(0, 0, 40, false).await;

    // Held until the wait is over: still queued.
    let a = Uuid::now_v7();
    let ra = r.enqueue(a, "arena8").await;
    let started = std::time::Instant::now();
    let (s, _) = r.hold(a, &ra, Duration::from_millis(600)).await;
    assert_eq!(s, RequestStatus::Queued);
    assert!(started.elapsed() >= Duration::from_millis(600));

    // The fill wait passes: the held request forms the match itself, with no cron run.
    r.clock.advance(FILL_WAIT);
    let (s, t) = r.hold(a, &ra, Duration::from_secs(5)).await;
    assert_eq!(s, RequestStatus::Matched);
    verify(&t.unwrap(), "g1");

    // A cancel answers the held request at once.
    let b = Uuid::now_v7();
    let rb = r.enqueue(b, "arena8").await;
    let started = std::time::Instant::now();
    let user = b.to_string();
    let (held, cancelled) = tokio::join!(r.hold(b, &rb, Duration::from_secs(5)), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        r.cases.cancel(&user, &rb).await
    });
    cancelled.unwrap();
    assert_eq!(held.0, RequestStatus::Cancelled);
    assert!(
        started.elapsed() < Duration::from_millis(450),
        "woken by the cancel"
    );
}
