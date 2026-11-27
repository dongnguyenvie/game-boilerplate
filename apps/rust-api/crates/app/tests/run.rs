//! Process-level tests of `rb_app::run`: boot on the memory drivers, the shutdown steps
//! on SIGTERM, the worker role, the refusals. They share one test function because a SIGTERM goes
//! to the whole test process: the scenarios run one after the other, never in parallel.
//!
//! The database is dead (nothing listens on port 1) unless `TEST_DATABASE_URL` names a migrated
//! one, which adds the `/readyz` 200 half.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rb_app::{AppRunError, Role, run};
use rb_kernel_config::{Config, Vars};

const DEAD_DB: &str = "postgres://postgres:pw@127.0.0.1:1/none?sslmode=disable";

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    async fn wait_for(&self, needle: &str) {
        for _ in 0..600 {
            if self.text().contains(needle) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("log never said {needle:?}:\n{}", self.text());
    }

    async fn wait_for_after(&self, from: usize, needle: &str) {
        for _ in 0..600 {
            if self.text()[from..].contains(needle) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("log never said {needle:?}:\n{}", &self.text()[from..]);
    }
}

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
    type Writer = Logs;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// One RS256 pair for every `run()` of the test, made before any timed step: with empty JWT keys
/// each boot would make its own, seconds of bignum work in a debug build under load,
/// and the "port is taken" refusal would time that instead of the boot.
fn jwt_keys() -> &'static rb_infra_security::KeyPair {
    static KEYS: OnceLock<rb_infra_security::KeyPair> = OnceLock::new();
    KEYS.get_or_init(|| rb_infra_security::generate_key_pair().unwrap())
}

fn config(port: u16, extra: &[(&str, &str)]) -> Config {
    let db = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DEAD_DB.to_owned());
    let port = port.to_string();
    let keys = jwt_keys();
    let mut pairs = vec![
        ("PORT", port.as_str()),
        ("DATABASE_URL", db.as_str()),
        ("JWT_PRIVATE_KEY", keys.private_b64.as_str()),
        ("JWT_PUBLIC_KEY", keys.public_b64.as_str()),
        ("SHUTDOWN_TIMEOUT_MS", "6000"),
        ("SHUTDOWN_DRAIN_MS", "1500"),
    ];
    pairs.extend_from_slice(extra);
    Config::from_vars(&Vars::from_pairs(pairs)).unwrap()
}

/// One plain HTTP/1.1 request; the status and the body. `None` when nothing answers.
async fn get(port: u16, path: &str) -> Option<(u16, String)> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        write!(
            s,
            "GET {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n"
        )
        .ok()?;
        let mut raw = String::new();
        s.read_to_string(&mut raw).ok()?;
        let status = raw.split(' ').nth(1)?.parse().ok()?;
        let body = raw.split_once("\r\n\r\n").map(|(_, b)| b.to_owned())?;
        Some((status, body))
    })
    .await
    .unwrap()
}

async fn until_up(port: u16) {
    for _ in 0..400 {
        if matches!(get(port, "/healthz").await, Some((200, _))) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the API never answered /healthz");
}

fn sigterm() {
    let status = std::process::Command::new("kill")
        .args(["-TERM", &std::process::id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
}

#[tokio::test]
async fn run_boots_and_shuts_down() {
    let logs = Logs::default();
    tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .init();
    jwt_keys();

    refusals().await;
    api_boots_and_drains(&logs).await;
    worker_boots_and_idles(&logs).await;
}

/// Refusals come before anything is built or bound.
async fn refusals() {
    // Workers off on the memory queue: nothing would run the jobs.
    let err = run(config(free_port(), &[]), Role::api(false))
        .await
        .unwrap_err();
    assert!(matches!(err, AppRunError::Refused(_)), "{err:?}");
    assert!(err.to_string().contains("QUEUE_DRIVER"), "{err}");

    // A port that is taken: the listener error comes back, the process does not hang.
    let taken = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let started = Instant::now();
    let err = run(config(port, &[]), Role::api(true)).await.unwrap_err();
    assert!(matches!(err, AppRunError::Http(_)), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(6));
}

/// `rb_bin_api` on memory drivers: up with the database down (`/healthz` 200, `/readyz` 503, or
/// 200 when a migrated database is given), then the shutdown steps on SIGTERM.
async fn api_boots_and_drains(logs: &Logs) {
    let from = logs.text().len();
    let port = free_port();
    let cfg = config(
        port,
        &[
            ("SHUTDOWN_DRAIN_MS", "1500"),
            ("SHUTDOWN_TIMEOUT_MS", "6000"),
        ],
    );
    let has_db = std::env::var("TEST_DATABASE_URL").is_ok();
    let task = tokio::spawn(run(cfg, Role::api(true)));
    until_up(port).await;

    let (status, body) = get(port, "/healthz").await.unwrap();
    assert_eq!(status, 200);
    assert!(body.contains("\"ok\""), "{body}");
    let (ready, body) = get(port, "/readyz").await.unwrap();
    if has_db {
        assert_eq!(ready, 200, "{body}");
    } else {
        assert_eq!(ready, 503, "{body}");
        assert!(body.contains("TEMPORARILY_UNAVAILABLE"), "{body}");
        // The cause is logged, not sent.
        assert!(!body.contains("127.0.0.1"), "{body}");
    }
    // A module route reads the database: served with one, not without. An unknown path is the
    // contract's own 404 either way.
    if has_db {
        assert_eq!(get(port, "/v1/app/status").await.unwrap().0, 200);
    }
    assert_eq!(get(port, "/v1/nope").await.unwrap().0, 404);

    // SIGTERM: readiness turns 503 and HTTP keeps serving for the drain.
    let signalled = Instant::now();
    sigterm();
    logs.wait_for("shutting down").await;
    let mut drained = false;
    for _ in 0..20 {
        match get(port, "/readyz").await {
            Some((503, body)) if body.contains("shutting down") => drained = true,
            Some(_) | None => {}
        }
        if drained {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if has_db {
        assert!(
            drained,
            "/readyz never said `shutting down` during the drain"
        );
    }
    assert_eq!(
        get(port, "/healthz").await.map(|r| r.0),
        Some(200),
        "HTTP keeps serving during the drain"
    );

    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("run did not return within the shutdown budget")
        .unwrap();
    result.unwrap();
    let took = signalled.elapsed();
    assert!(
        took >= Duration::from_millis(1400),
        "the drain was cut short: {took:?}"
    );
    assert!(
        took < Duration::from_secs(6),
        "past SHUTDOWN_TIMEOUT_MS: {took:?}"
    );
    // Nothing answers any more.
    assert!(get(port, "/healthz").await.is_none());

    // The shutdown order: boot, listening, shutting down, then analytics, pubsub, cache, db,
    // and `stopped` last.
    let order = [
        "boot",
        "listening",
        "shutting down",
        "component=\"analytics\"",
        "component=\"pubsub\"",
        "component=\"cache\"",
        "component=\"db\"",
        "stopped",
    ];
    let log = logs.text()[from..].to_owned();
    let mut last = 0;
    for needle in order {
        let from = log[last..].find(needle).unwrap_or_else(|| {
            panic!("`{needle}` missing or out of order after byte {last} in:\n{log}")
        });
        last += from + needle.len();
    }
    assert!(
        log.contains("workers, schedules and events relay running"),
        "{log}"
    );
}

/// `rb_bin_worker`: workers and relay, no HTTP, stops on the signal.
async fn worker_boots_and_idles(logs: &Logs) {
    let port = free_port();
    let before = logs.text().len();
    let task = tokio::spawn(run(
        config(port, &[("SHUTDOWN_DRAIN_MS", "500")]),
        Role::worker(),
    ));
    logs.wait_for_after(before, "workers, schedules and events relay running")
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !task.is_finished(),
        "the worker role idles until the signal"
    );
    assert!(
        get(port, "/healthz").await.is_none(),
        "the worker role serves no HTTP"
    );

    let signalled = Instant::now();
    sigterm();
    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("the worker did not stop")
        .unwrap();
    result.unwrap();
    assert!(signalled.elapsed() < Duration::from_secs(6));
    let log = logs.text();
    let tail = &log[before..];
    assert!(
        tail.contains("shutting down") && tail.contains("stopped"),
        "{tail}"
    );
    assert!(tail.contains("component=\"db\""), "{tail}");
}
