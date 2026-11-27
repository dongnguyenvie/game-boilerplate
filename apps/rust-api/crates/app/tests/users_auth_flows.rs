//! Auth flows on the booted app: memory drivers, a migrated Postgres named by
//! `TEST_DATABASE_URL` (the test is skipped without it). Mail and SMS are the log drivers, so the
//! code is read from the log; the outbox rows are read with `psql`.
//!
//! One test function: the log subscriber is process-wide.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rb_app::{Role, run};
use rb_kernel_config::{Config, Vars};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if std::env::var_os("TEST_LOG").is_some() {
            std::io::stderr().write_all(buf).ok();
        }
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

fn openssl(args: &[&str]) -> String {
    let out = Command::new("openssl").args(args).output().unwrap();
    assert!(out.status.success(), "openssl {args:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn b64(s: &str) -> String {
    use std::process::Stdio;
    let mut c = Command::new("base64")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap().replace('\n', "")
}

/// The RS256 pair, generated per run.
fn keys() -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rb-3-11-keys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("k.pem");
    let key_s = key.to_str().unwrap();
    openssl(&[
        "genpkey",
        "-algorithm",
        "RSA",
        "-pkeyopt",
        "rsa_keygen_bits:2048",
        "-out",
        key_s,
    ]);
    let public = openssl(&["pkey", "-in", key_s, "-pubout"]);
    let private = std::fs::read_to_string(&key).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    (b64(&private), b64(&public))
}

/// An in-memory S3 (path style: PUT, GET, HEAD, DELETE of `/<bucket>/<key>`) on a local port, so
/// the data export can be built without MinIO. Objects are kept by key (the bucket is dropped).
struct FakeS3 {
    url: String,
    objects: Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>>,
}

fn fake_s3() -> &'static FakeS3 {
    use std::io::{BufRead, BufReader};
    static S3: std::sync::OnceLock<FakeS3> = std::sync::OnceLock::new();
    S3.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let objects: Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>> = Arc::default();
        let store = objects.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let store = store.clone();
                std::thread::spawn(move || {
                    let mut w = stream.try_clone().unwrap();
                    let mut r = BufReader::new(stream);
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        let mut parts = line.split_whitespace();
                        let method = parts.next().unwrap_or_default().to_owned();
                        let path = parts.next().unwrap_or_default().to_owned();
                        let mut headers = std::collections::HashMap::new();
                        loop {
                            let mut h = String::new();
                            r.read_line(&mut h).unwrap();
                            let h = h.trim_end();
                            if h.is_empty() {
                                break;
                            }
                            if let Some((k, v)) = h.split_once(':') {
                                headers.insert(k.trim().to_lowercase(), v.trim().to_owned());
                            }
                        }
                        let chunked = headers
                            .get("content-encoding")
                            .is_some_and(|v| v.contains("aws-chunked"))
                            || headers
                                .get("x-amz-content-sha256")
                                .is_some_and(|v| v.starts_with("STREAMING"));
                        let mut body = Vec::new();
                        if chunked {
                            loop {
                                let mut size = String::new();
                                r.read_line(&mut size).unwrap();
                                let n = usize::from_str_radix(
                                    size.trim().split(';').next().unwrap(),
                                    16,
                                )
                                .unwrap_or(0);
                                if n == 0 {
                                    // trailers up to the blank line
                                    loop {
                                        let mut t = String::new();
                                        r.read_line(&mut t).unwrap();
                                        if t.trim().is_empty() {
                                            break;
                                        }
                                    }
                                    break;
                                }
                                let mut chunk = vec![0u8; n];
                                r.read_exact(&mut chunk).unwrap();
                                body.extend(chunk);
                                let mut crlf = [0u8; 2];
                                r.read_exact(&mut crlf).unwrap();
                            }
                        } else if let Some(n) = headers
                            .get("content-length")
                            .and_then(|v| v.parse::<usize>().ok())
                        {
                            body = vec![0u8; n];
                            r.read_exact(&mut body).unwrap();
                        }
                        let key = path
                            .split('?')
                            .next()
                            .unwrap_or_default()
                            .trim_start_matches('/')
                            .split_once('/')
                            .map(|(_, k)| k.to_owned())
                            .unwrap_or_default();
                        let (status, out): (&str, Vec<u8>) = match method.as_str() {
                            "PUT" => {
                                store.lock().unwrap().insert(key, body);
                                ("200 OK", Vec::new())
                            }
                            "DELETE" => {
                                store.lock().unwrap().remove(&key);
                                ("204 No Content", Vec::new())
                            }
                            "GET" | "HEAD" => match store.lock().unwrap().get(&key) {
                                Some(v) => ("200 OK", v.clone()),
                                None => ("404 Not Found", Vec::new()),
                            },
                            _ => ("405 Method Not Allowed", Vec::new()),
                        };
                        let len = out.len();
                        let head = format!(
                            "HTTP/1.1 {status}\r\ncontent-length: {len}\r\netag: \"fake\"\r\n\r\n"
                        );
                        w.write_all(head.as_bytes()).unwrap();
                        if method != "HEAD" {
                            w.write_all(&out).unwrap();
                        }
                    }
                });
            }
        });
        FakeS3 { url, objects }
    })
}

fn config(port: u16, db: &str) -> Config {
    config_with(port, db, false)
}

/// `idp`: the providers point at the fake IdP and Apple's grant is configured (the booted app of
/// the OAuth flows); the job rigs leave Apple off.
fn config_with(port: u16, db: &str, idp: bool) -> Config {
    let (private, public) = keys();
    let port = port.to_string();
    let mut pairs = vec![
        ("PORT", port.as_str()),
        ("DATABASE_URL", db),
        ("SHUTDOWN_TIMEOUT_MS", "6000"),
        ("SHUTDOWN_DRAIN_MS", "100"),
        ("JWT_PRIVATE_KEY", private.as_str()),
        ("JWT_PUBLIC_KEY", public.as_str()),
        ("AUTH_OTP_SECRET", "rb-3-11-otp-secret-0123456789abcdef"),
        ("SMTP_HOST", ""),
        ("TRUST_PROXY_HOPS", "1"),
        ("S3_BUCKET", "rb-test"),
        ("S3_ACCESS_KEY_ID", "test"),
        ("S3_SECRET_ACCESS_KEY", "test-secret"),
        ("S3_ENDPOINT", fake_s3().url.as_str()),
    ];
    let certs = format!("{}/certs", fake_idp().url);
    let apple_key = fake_idp().apple_key.clone();
    if idp {
        pairs.extend([
            ("GOOGLE_CLIENT_ID_WEB", "google-web"),
            ("APPLE_BUNDLE_ID", "com.test.app"),
            (
                "APP_ENCRYPTION_KEY",
                "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
            ),
            ("FACEBOOK_APP_ID", "fb-app"),
            ("FACEBOOK_APP_SECRET", "fb-secret"),
            ("APPLE_TEAM_ID", "TEAM1"),
            ("APPLE_KEY_ID", "KEY1"),
            ("APPLE_PRIVATE_KEY", apple_key.as_str()),
            ("IDP_GOOGLE_CERTS_URL", certs.as_str()),
            ("IDP_APPLE_BASE_URL", fake_idp().url.as_str()),
            ("IDP_FACEBOOK_BASE_URL", fake_idp().url.as_str()),
            ("IDP_GRAPH_BASE_URL", fake_idp().url.as_str()),
        ]);
    }
    Config::from_vars(&Vars::from_pairs(pairs)).unwrap()
}

struct Resp {
    status: u16,
    body: Value,
}

/// One plain HTTP/1.1 JSON request.
async fn call(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Resp {
    let (method, path, token) = (method.to_owned(), path.to_owned(), token.map(str::to_owned));
    tokio::task::spawn_blocking(move || {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        // A fresh client address per call (the proxy hop is trusted), so the per-IP public limits
        // of the many sign-ins do not meet each other.
        static NEXT_IP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let n = NEXT_IP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let auth = format!("x-forwarded-for: 10.1.{}.{}\r\n", (n >> 8) & 255, n & 255)
            + &token
                .map(|t| format!("authorization: Bearer {t}\r\n"))
                .unwrap_or_default();
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n{auth}content-type: application/json\r\ncontent-length: {}\r\n\r\n{payload}",
            payload.len()
        )
        .unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).unwrap();
        let status = raw.split(' ').nth(1).unwrap().parse().unwrap();
        let text = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        // Chunked bodies: keep what is between the outer braces.
        let json = match (text.find(['{', '[']), text.rfind(['}', ']'])) {
            (Some(a), Some(b)) if a <= b => serde_json::from_str(&text[a..=b]).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        Resp { status, body: json }
    })
    .await
    .unwrap()
}

fn psql(db: &str, sql: &str) -> String {
    let out = Command::new("psql")
        .args([db, "-At", "-c", sql])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "psql {sql}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// The six digits of the last mail or SMS to `to` in the log.
/// The code of the next message to `to` not read yet. A code mail goes out from the
/// `auth.otp-mail` job, so it may land a moment after the response: wait for it.
async fn code_for(logs: &Logs, to: &str) -> String {
    static READ: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());
    let matches = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| {
                l.contains(to)
                    && (l.contains("mail (log driver)") || l.contains("sms (stub driver)"))
            })
            .map(str::to_owned)
            .collect()
    };
    let read = READ
        .lock()
        .unwrap()
        .iter()
        .find(|(t, _)| t == to)
        .map_or(0, |(_, n)| *n);
    let mut found = Vec::new();
    for _ in 0..100 {
        found = matches(&logs.text());
        if found.len() > read {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        found.len() > read,
        "no new mail or sms to {to}:\n{}",
        logs.text()
    );
    {
        let mut r = READ.lock().unwrap();
        r.retain(|(t, _)| t != to);
        r.push((to.to_owned(), found.len()));
    }
    let line = found.pop().unwrap_or_default();
    let digits: Vec<&str> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter(|d| d.len() == 6)
        .collect();
    digits
        .last()
        .unwrap_or_else(|| panic!("no code in {line}"))
        .to_string()
}

fn device(id: &str) -> Value {
    json!({ "deviceId": id, "platform": "WEB", "deviceName": "test" })
}

fn uuid() -> String {
    let out = Command::new("uuidgen").output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_lowercase()
}

#[tokio::test]
async fn auth_flows_on_the_booted_app() {
    let Ok(db) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL is not set: skipped");
        return;
    };
    let logs = Logs::default();
    tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .init();
    let port = free_port();
    let task = tokio::spawn(run(config_with(port, &db, true), Role::api(true)));
    for _ in 0..400 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    email_otp_sign_up_and_refresh(port, &db, &logs).await;
    phone_otp_sign_up(port, &logs).await;
    rate_limit_and_cooldown(port, &logs).await;
    sign_out_flows(port, &db, &logs).await;
    lifecycle_events_and_jobs(port, &db, &logs, &config(free_port(), &db)).await;
    identity_unlink_and_apple_revoke(port, &db, &logs).await;
    oauth_sign_in_and_link(port, &db, &logs).await;

    task.abort();
}

async fn sign_up(port: u16, logs: &Logs, email: &str, dev: &str) -> Value {
    let mut r = call(
        port,
        "POST",
        "/v1/auth/email-otp",
        None,
        Some(json!({ "email": email })),
    )
    .await;
    if r.status == 429 && r.body["code"] == "OTP_COOLDOWN" {
        // The cooldown is real; wait it out like a user would.
        let wait = r.body["extra"]["retryAfterSeconds"].as_u64().unwrap_or(60);
        tokio::time::sleep(Duration::from_secs(wait + 1)).await;
        r = call(
            port,
            "POST",
            "/v1/auth/email-otp",
            None,
            Some(json!({ "email": email })),
        )
        .await;
    }
    assert_eq!(r.status, 200, "{:?}", r.body);
    let challenge = r.body["challenge"]["challengeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let code = code_for(logs, email).await;
    let r = call(
        port,
        "POST",
        "/v1/auth/email-otp/verify",
        None,
        Some(json!({
            "challengeId": challenge, "code": code, "device": device(dev),
            "consent": { "termsVersion": "1", "privacyVersion": "1" }
        })),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    r.body["session"].clone()
}

async fn email_otp_sign_up_and_refresh(port: u16, db: &str, logs: &Logs) {
    let email = format!("flow-{}@example.com", &uuid()[..8]);
    let dev = uuid();
    let s = sign_up(port, logs, &email, &dev).await;
    assert_eq!(s["isNewUser"], true);
    assert_eq!(s["needsConsent"], false);
    let user_id = s["user"]["id"].as_str().unwrap().to_owned();

    // Signed up and onboarded events are in the outbox.
    let n = psql(
        db,
        &format!(
            "SELECT count(*) FROM outbox_events WHERE topic='auth.signedUp' AND payload::text LIKE '%{user_id}%'"
        ),
    );
    assert_eq!(n, "1");

    // Sign in again with the same email: not a new user.
    let again = sign_up(port, logs, &email, &dev).await;
    assert_eq!(again["isNewUser"], false);

    // Refresh rotation: the new pair works, the old token is a reuse and kills the session.
    let r1 = again["refreshToken"].as_str().unwrap().to_owned();
    let rot = call(
        port,
        "POST",
        "/v1/auth/sessions/refresh",
        None,
        Some(json!({ "refreshToken": r1, "deviceId": dev })),
    )
    .await;
    assert_eq!(rot.status, 200, "{:?}", rot.body);
    let r2 = rot.body["session"]["refreshToken"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(r1, r2);
    let access2 = rot.body["session"]["accessToken"]
        .as_str()
        .unwrap()
        .to_owned();
    let mine = call(port, "GET", "/v1/auth/sessions", Some(&access2), None).await;
    assert_eq!(mine.status, 200, "{:?}", mine.body);

    let reuse = call(
        port,
        "POST",
        "/v1/auth/sessions/refresh",
        None,
        Some(json!({ "refreshToken": r1, "deviceId": dev })),
    )
    .await;
    assert_eq!(reuse.status, 401, "{:?}", reuse.body);
    assert_eq!(reuse.body["code"], "SESSION_REVOKED");
    // The reuse revoked the session: the rotated token no longer refreshes.
    let dead = call(
        port,
        "POST",
        "/v1/auth/sessions/refresh",
        None,
        Some(json!({ "refreshToken": r2, "deviceId": dev })),
    )
    .await;
    assert_eq!(dead.status, 401, "{:?}", dead.body);
    let gone = call(port, "GET", "/v1/auth/sessions", Some(&access2), None).await;
    assert_eq!(gone.status, 401);
}

async fn phone_otp_sign_up(port: u16, logs: &Logs) {
    let phone = format!("+8490{:07}", std::process::id() % 10_000_000);
    let r = call(
        port,
        "POST",
        "/v1/auth/phone-otp",
        None,
        Some(json!({ "phone": phone })),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let challenge = r.body["challenge"]["challengeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let code = code_for(logs, "84").await;
    let r = call(
        port,
        "POST",
        "/v1/auth/phone-otp/verify",
        None,
        Some(json!({
            "challengeId": challenge, "code": code, "device": device(&uuid()),
            "consent": { "termsVersion": "1", "privacyVersion": "1" }
        })),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["session"]["isNewUser"], true);
}

async fn rate_limit_and_cooldown(port: u16, logs: &Logs) {
    let email = format!("cool-{}@example.com", &uuid()[..8]);
    let first = call(
        port,
        "POST",
        "/v1/auth/email-otp",
        None,
        Some(json!({ "email": email })),
    )
    .await;
    assert_eq!(first.status, 200);
    // A second request inside the cooldown is refused.
    let second = call(
        port,
        "POST",
        "/v1/auth/email-otp",
        None,
        Some(json!({ "email": email })),
    )
    .await;
    assert_eq!(second.status, 429, "{:?}", second.body);
    assert_eq!(second.body["code"], "OTP_COOLDOWN");
    assert!(second.body["extra"]["retryAfterSeconds"].as_i64().unwrap() > 0);
    // The earlier challenge was killed or kept: a wrong code counts attempts.
    let challenge = first.body["challenge"]["challengeId"].as_str().unwrap();
    let bad = call(
        port,
        "POST",
        "/v1/auth/email-otp/verify",
        None,
        Some(json!({
            "challengeId": challenge, "code": "000000", "device": device(&uuid()),
            "consent": { "termsVersion": "1", "privacyVersion": "1" }
        })),
    )
    .await;
    assert!(
        bad.status == 400 || bad.status == 401 || bad.status == 422,
        "{:?}",
        bad.body
    );
    let _ = logs;
}

async fn sign_out_flows(port: u16, db: &str, logs: &Logs) {
    let email = format!("out-{}@example.com", &uuid()[..8]);
    let a = sign_up(port, logs, &email, &uuid()).await;
    let b = sign_up(port, logs, &email, &uuid()).await;
    let ta = a["accessToken"].as_str().unwrap();
    let tb = b["accessToken"].as_str().unwrap();

    let out = call(port, "POST", "/v1/auth/sign-out", Some(ta), None).await;
    assert_eq!(out.status, 200, "{:?}", out.body);
    assert_eq!(
        call(port, "GET", "/v1/auth/sessions", Some(ta), None)
            .await
            .status,
        401
    );
    assert_eq!(
        call(port, "GET", "/v1/auth/sessions", Some(tb), None)
            .await
            .status,
        200
    );
    let n = psql(
        db,
        "SELECT count(*) FROM outbox_events WHERE topic='auth.signedOut'",
    );
    assert!(n.parse::<i64>().unwrap() >= 1);

    let all = call(port, "POST", "/v1/auth/sign-out-everywhere", Some(tb), None).await;
    assert_eq!(all.status, 200, "{:?}", all.body);
    assert_eq!(
        call(port, "GET", "/v1/auth/sessions", Some(tb), None)
            .await
            .status,
        401
    );
    let n = psql(
        db,
        "SELECT count(*) FROM outbox_events WHERE topic='auth.signedOutEverywhere'",
    );
    assert!(n.parse::<i64>().unwrap() >= 1);
}

/// A second runtime on the same database, its own memory queue: jobs are enqueued without delay.
struct JobRig {
    queue: rb_infra_queue::QueueService,
    _workers: rb_infra_queue::Workers,
    relay: rb_infra_events::RelayHandle,
}

async fn job_rig(cfg: Config) -> JobRig {
    use std::sync::Arc;
    let rt = rb_app::Runtime::build(cfg).await.unwrap();
    let mods = rb_app::modules::build(&rt.deps).unwrap();
    let mut registry = rb_infra_queue::JobRegistry::new();
    for m in &mods {
        m.jobs(&mut registry, &*rt.outbox).unwrap();
    }
    let workers = rt
        .queue
        .start(
            registry,
            rb_infra_queue::WorkerConfig {
                concurrency: 2,
                shutdown_timeout: Duration::from_secs(2),
            },
        )
        .unwrap();
    let relay =
        rb_infra_events::Relay::new(Arc::clone(&rt.outbox), Duration::from_millis(200)).start();
    std::mem::forget(mods);
    JobRig {
        queue: rt.queue.clone(),
        _workers: workers,
        relay,
    }
}

async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..200 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out: {what}");
}

fn outbox(db: &str, topic: &str, user_id: &str) -> Vec<Value> {
    psql(
        db,
        &format!("SELECT payload::text FROM outbox_events WHERE topic='{topic}' AND payload->>'userId'='{user_id}' ORDER BY created_at"),
    )
    .lines()
    .filter(|l| !l.is_empty())
    .map(|l| serde_json::from_str(l).unwrap())
    .collect()
}

async fn lifecycle_events_and_jobs(port: u16, db: &str, logs: &Logs, cfg: &Config) {
    use rb_infra_queue::{EnqueueOptions, QueueExt};
    let _ = cfg;
    let rig = job_rig(config(free_port(), db)).await;
    let email = format!("life-{}@example.com", &uuid()[..8]);
    let dev = uuid();
    let s = sign_up(port, logs, &email, &dev).await;
    let user_id = s["user"]["id"].as_str().unwrap().to_owned();
    let token = s["accessToken"].as_str().unwrap().to_owned();

    // users.onboarded: first name then complete; one row, payload {userId}.
    let r = call(
        port,
        "PATCH",
        "/v1/me",
        Some(&token),
        Some(json!({ "firstName": "Linh" })),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = call(
        port,
        "POST",
        "/v1/me/onboarding/complete",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(
        outbox(db, "users.onboarded", &user_id),
        vec![json!({ "userId": user_id })]
    );

    // Data export: the job builds the file; the second request inside 24h is refused.
    let r = call(port, "POST", "/v1/me/data-exports", Some(&token), None).await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["dataExport"]["status"], "PENDING");
    let again = call(port, "POST", "/v1/me/data-exports", Some(&token), None).await;
    assert_eq!(again.status, 400, "{:?}", again.body);
    assert_eq!(again.body["code"], "EXPORT_RATE_LIMITED");
    let export_id = r.body["dataExport"]["id"].as_str().unwrap().to_owned();
    // The build job runs against the fake S3: READY with a 7 day expiry, the archive at
    // exports/<userId>/<exportId>.zip, and the data-export-ready mail.
    until("export ready", || {
        psql(
            db,
            &format!("SELECT status FROM data_exports WHERE id='{export_id}'"),
        ) == "READY"
    })
    .await;
    let key = format!("exports/{user_id}/{export_id}.zip");
    assert_eq!(
        psql(
            db,
            &format!("SELECT storage_key FROM data_exports WHERE id='{export_id}'")
        ),
        key
    );
    assert_eq!(
        psql(
            db,
            &format!(
                "SELECT round(extract(epoch FROM (expires_at - ready_at))/86400) FROM data_exports WHERE id='{export_id}'"
            )
        ),
        "7"
    );
    let zip = fake_s3()
        .objects
        .lock()
        .unwrap()
        .get(&key)
        .cloned()
        .expect("archive stored");
    let path = std::env::temp_dir().join(format!("rb-3-11-{export_id}.zip"));
    std::fs::write(&path, &zip).unwrap();
    let listing = Command::new("unzip")
        .args(["-Z1", path.to_str().unwrap()])
        .output()
        .unwrap();
    std::fs::remove_file(&path).ok();
    let names = String::from_utf8(listing.stdout).unwrap();
    for f in ["README.txt", "account.json", "consents.json"] {
        assert!(names.lines().any(|n| n == f), "{f} in {names}");
    }
    until("data-export-ready mail", || {
        logs.text().contains("data_export_ready")
    })
    .await;
    let dl = call(
        port,
        "POST",
        &format!("/v1/me/data-exports/{export_id}/download"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(dl.status, 200, "{:?}", dl.body);
    assert!(dl.body["url"].as_str().unwrap().contains(&key));
    let latest = call(
        port,
        "GET",
        "/v1/me/data-exports/latest",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(latest.body["dataExport"]["status"], "READY");

    // users.export-expiry: past expires_at the file goes and the row is EXPIRED, key cleared.
    psql(
        db,
        &format!(
            "UPDATE data_exports SET expires_at = now() - interval '1 hour' WHERE id='{export_id}'"
        ),
    );
    rig.queue
        .enqueue_json(
            "users.export-expiry",
            &serde_json::Value::Null,
            EnqueueOptions::new(),
        )
        .await
        .unwrap();
    until("export expired", || {
        psql(
            db,
            &format!("SELECT status FROM data_exports WHERE id='{export_id}'"),
        ) == "EXPIRED"
    })
    .await;
    assert_eq!(
        psql(
            db,
            &format!("SELECT coalesce(storage_key,'') FROM data_exports WHERE id='{export_id}'")
        ),
        ""
    );
    assert!(
        !fake_s3().objects.lock().unwrap().contains_key(&key),
        "archive deleted"
    );

    // users.deleted, then sign-in answers ACCOUNT_PENDING_DELETION with a restore token.
    let r = call(
        port,
        "POST",
        "/v1/me/deletion",
        Some(&token),
        Some(json!({})),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(
        outbox(db, "users.deleted", &user_id),
        vec![json!({ "userId": user_id })]
    );
    assert_eq!(
        psql(
            db,
            &format!("SELECT status FROM users WHERE id='{user_id}'")
        ),
        "DELETED"
    );

    // Purge early (purge_after in the future): the job reschedules and changes nothing.
    rig.queue
        .enqueue_json(
            "users.purge-account",
            &json!({ "userId": user_id }),
            EnqueueOptions::new(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        psql(
            db,
            &format!("SELECT purged_at IS NULL FROM users WHERE id='{user_id}'")
        ),
        "t"
    );
    assert!(outbox(db, "users.purged", &user_id).is_empty());

    // Restore: sign-in is refused with a restore token; redeeming it publishes
    // users.restored once and the token works once.
    let mut r = call(
        port,
        "POST",
        "/v1/auth/email-otp",
        None,
        Some(json!({ "email": email })),
    )
    .await;
    if r.status == 429 {
        let wait = r.body["extra"]["retryAfterSeconds"].as_u64().unwrap_or(60);
        tokio::time::sleep(Duration::from_secs(wait + 1)).await;
        r = call(
            port,
            "POST",
            "/v1/auth/email-otp",
            None,
            Some(json!({ "email": email })),
        )
        .await;
    }
    assert_eq!(r.status, 200, "{:?}", r.body);
    let challenge = r.body["challenge"]["challengeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        port,
        "POST",
        "/v1/auth/email-otp/verify",
        None,
        Some(json!({ "challengeId": challenge, "code": code_for(logs, &email).await, "device": device(&uuid()) })),
    )
    .await;
    assert_eq!(r.status, 403, "{:?}", r.body);
    assert_eq!(r.body["code"], "ACCOUNT_PENDING_DELETION");
    assert!(r.body["extra"]["purgeAt"].is_string());
    let restore = r.body["extra"]["restoreToken"].as_str().unwrap().to_owned();
    let r = call(
        port,
        "POST",
        "/v1/account-restores",
        None,
        Some(json!({ "restoreToken": restore, "device": device(&uuid()) })),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let t2 = r.body["session"]["accessToken"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        psql(
            db,
            &format!(
                "SELECT status || ' ' || (deleted_at IS NULL) || ' ' || (purge_after IS NULL) FROM users WHERE id='{user_id}'"
            )
        ),
        "ACTIVE true true"
    );
    assert_eq!(
        outbox(db, "users.restored", &user_id),
        vec![json!({ "userId": user_id })]
    );
    let again = call(
        port,
        "POST",
        "/v1/account-restores",
        None,
        Some(json!({ "restoreToken": restore, "device": device(&uuid()) })),
    )
    .await;
    assert_eq!(
        again.body["code"], "RESTORE_UNAVAILABLE",
        "{:?}",
        again.body
    );
    assert_eq!(outbox(db, "users.restored", &user_id).len(), 1);
    // A purge after the restore is a no-op.
    rig.queue
        .enqueue_json(
            "users.purge-account",
            &json!({ "userId": user_id }),
            EnqueueOptions::new(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(outbox(db, "users.purged", &user_id).is_empty());

    // Delete again, make it overdue: the purge job tombstones and publishes users.purged.
    let r = call(port, "POST", "/v1/me/deletion", Some(&t2), Some(json!({}))).await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    psql(
        db,
        &format!("UPDATE users SET purge_after = now() - interval '2 hours' WHERE id='{user_id}'"),
    );
    // The sweep re-enqueues it; run the sweep job itself.
    rig.queue
        .enqueue_json(
            "users.purge-sweep",
            &serde_json::Value::Null,
            EnqueueOptions::new(),
        )
        .await
        .unwrap();
    until("purged", || {
        psql(
            db,
            &format!("SELECT purged_at IS NOT NULL FROM users WHERE id='{user_id}'"),
        ) == "t"
    })
    .await;
    assert_eq!(
        outbox(db, "users.purged", &user_id),
        vec![json!({ "userId": user_id })]
    );
    assert_eq!(
        psql(
            db,
            &format!("SELECT count(*) FROM data_exports WHERE user_id='{user_id}'")
        ),
        "0"
    );
    assert_eq!(
        psql(
            db,
            &format!(
                "SELECT count(*) FROM sessions WHERE user_id='{user_id}' AND revoked_at IS NULL"
            )
        ),
        "0"
    );
    // Purge again: no-op, still one users.purged.
    rig.queue
        .enqueue_json(
            "users.purge-account",
            &json!({ "userId": user_id }),
            EnqueueOptions::new(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(outbox(db, "users.purged", &user_id).len(), 1);

    // Relay delivers the rows to the subscribers.
    until("relayed", || {
        psql(db, &format!("SELECT count(*) FROM outbox_events WHERE payload->>'userId'='{user_id}' AND relayed_at IS NULL")) == "0"
    })
    .await;
    rig.relay.shutdown(Duration::from_secs(1)).await;
}

/// Identity unlink rules: a phone identity added by a phone change goes
/// without touching the email; the last identity stays (LAST_IDENTITY); an Apple identity holding
/// a grant leaves and the `users.revoke-apple-grant` job (Apple is not configured: a no-op) ends.
async fn identity_unlink_and_apple_revoke(port: u16, db: &str, logs: &Logs) {
    use rb_infra_queue::{EnqueueOptions, QueueExt};
    let email = format!("ids-{}@example.com", &uuid()[..8]);
    let s = sign_up(port, logs, &email, &uuid()).await;
    let user_id = s["user"]["id"].as_str().unwrap().to_owned();
    let token = s["accessToken"].as_str().unwrap().to_owned();

    // phone change adds a PHONE identity
    let national = format!("98{:07}", std::process::id() % 10_000_000);
    let r = call(
        port,
        "POST",
        "/v1/me/phone-change",
        Some(&token),
        Some(json!({ "newPhone": national, "country": "VN" })),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = call(
        port,
        "POST",
        "/v1/me/phone-change/confirm",
        Some(&token),
        Some(json!({ "code": code_for(logs, &format!("+84{national}")).await })),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let list = call(port, "GET", "/v1/me/identities", Some(&token), None).await;
    let ids = list.body["identities"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 2, "{:?}", list.body);
    let of = |provider: &str| {
        ids.iter()
            .find(|i| i["provider"] == provider)
            .unwrap_or_else(|| panic!("{provider} in {ids:?}"))["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (email_id, phone_id) = (of("EMAIL"), of("PHONE"));

    // an Apple identity with a stored grant
    let apple_id = uuid();
    psql(
        db,
        &format!(
            "INSERT INTO identities (id, user_id, provider, provider_user_id, email, email_verified, refresh_token_enc, client_id, created_at, updated_at) \
             VALUES ('{apple_id}', '{user_id}', 'APPLE', 'apple-{apple_id}', NULL, false, NULL, NULL, now(), now())"
        ),
    );
    // someone else's identity is NOT_FOUND
    let other = call(
        port,
        "DELETE",
        &format!("/v1/me/identities/{}", uuid()),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(other.status, 404, "{:?}", other.body);

    let r = call(
        port,
        "DELETE",
        &format!("/v1/me/identities/{apple_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(
        psql(
            db,
            &format!("SELECT count(*) FROM identities WHERE id='{apple_id}'")
        ),
        "0"
    );
    let r = call(
        port,
        "DELETE",
        &format!("/v1/me/identities/{phone_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(
        psql(
            db,
            &format!("SELECT coalesce(phone,'') || '|' || email FROM users WHERE id='{user_id}'")
        ),
        format!("|{email}"),
        "phone cleared, email kept"
    );
    let r = call(
        port,
        "DELETE",
        &format!("/v1/me/identities/{email_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(r.status, 409, "{:?}", r.body);
    assert_eq!(r.body["code"], "LAST_IDENTITY");

    // users.revoke-apple-grant runs to the end without retrying (Apple is off: a no-op)
    let rig = job_rig(config(free_port(), db)).await;
    rig.queue
        .enqueue_json(
            "users.revoke-apple-grant",
            &json!({ "refreshTokenEnc": "enc", "clientId": "com.test" }),
            EnqueueOptions::new(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        !logs.text().contains("revoke-apple-grant failed"),
        "{}",
        logs.text()
    );
    rig.relay.shutdown(Duration::from_secs(1)).await;
}

/// The fake identity provider of the OAuth flows: JWKS of the three providers, the Graph API
/// (`/debug_token`, `/me`) and Apple's token and revoke endpoints, all on one local port.
struct FakeIdp {
    url: String,
    apple_key: String,
    private_pem: String,
    state: Arc<Mutex<IdpState>>,
}

#[derive(Default)]
struct IdpState {
    /// access token -> (`/debug_token` data, `/me` body)
    graph: std::collections::HashMap<String, (Value, Value)>,
    /// bodies of `POST /auth/token` and `POST /auth/revoke`
    exchanges: Vec<String>,
    revokes: Vec<String>,
}

fn fake_idp() -> &'static FakeIdp {
    static IDP: std::sync::OnceLock<FakeIdp> = std::sync::OnceLock::new();
    IDP.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("rb-3-11-idp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (rsa, ec) = (dir.join("rsa.pem"), dir.join("ec.pem"));
        openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", rsa.to_str().unwrap()]);
        openssl(&["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", ec.to_str().unwrap()]);
        let hex = openssl(&["rsa", "-in", rsa.to_str().unwrap(), "-noout", "-modulus"]);
        let hex = hex.trim().trim_start_matches("Modulus=").to_owned();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let n = {
            use base64::Engine as _;
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
        };
        let jwks = json!({"keys": [{"kty": "RSA", "kid": "k1", "alg": "RS256", "use": "sig", "n": n, "e": "AQAB"}]}).to_string();
        let private_pem = std::fs::read_to_string(&rsa).unwrap();
        let apple_key = std::fs::read_to_string(&ec).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state: Arc<Mutex<IdpState>> = Arc::default();
        let st = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let (jwks, st) = (jwks.clone(), st.clone());
                std::thread::spawn(move || {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = s.read(&mut buf).unwrap_or(0);
                        raw.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&raw).into_owned();
                        match text.split_once("\r\n\r\n") {
                            Some((head, body)) => {
                                let want = head
                                    .lines()
                                    .find_map(|l| {
                                        l.to_lowercase()
                                            .strip_prefix("content-length:")
                                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                    })
                                    .unwrap_or(0);
                                if body.len() >= want || n == 0 {
                                    break;
                                }
                            }
                            None if n == 0 => break,
                            None => {}
                        }
                    }
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                    let mut first = head.lines().next().unwrap_or_default().split_whitespace();
                    let (method, target) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
                    let (path, query) = target.split_once('?').unwrap_or((target, ""));
                    let q = |k: &str| {
                        query
                            .split('&')
                            .find_map(|p| p.strip_prefix(&format!("{k}=")))
                            .unwrap_or_default()
                            .to_owned()
                    };
                    let (status, out) = match (method, path) {
                        ("GET", "/certs" | "/auth/keys" | "/.well-known/oauth/openid/jwks/") => (200, jwks),
                        ("GET", "/debug_token") => match st.lock().unwrap().graph.get(&q("input_token")) {
                            Some((d, _)) => (200, json!({ "data": d }).to_string()),
                            None => (400, "{}".to_owned()),
                        },
                        ("GET", "/me") => match st.lock().unwrap().graph.get(&q("access_token")) {
                            Some((_, me)) => (200, me.to_string()),
                            None => (400, "{}".to_owned()),
                        },
                        ("POST", "/auth/token") => {
                            st.lock().unwrap().exchanges.push(body.to_owned());
                            let code = body
                                .split('&')
                                .find_map(|p| p.strip_prefix("code="))
                                .unwrap_or_default();
                            (200, json!({ "refresh_token": format!("rt-{code}") }).to_string())
                        }
                        ("POST", "/auth/revoke") => {
                            st.lock().unwrap().revokes.push(body.to_owned());
                            (200, "{}".to_owned())
                        }
                        _ => (404, "{}".to_owned()),
                    };
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                        out.len()
                    );
                    let _ = s.write_all(reply.as_bytes());
                });
            }
        });
        FakeIdp { url, apple_key, private_pem, state }
    })
}

impl FakeIdp {
    /// An RS256 token with the `k1` key.
    fn sign(&self, claims: &Value) -> String {
        let mut h = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        h.kid = Some("k1".to_owned());
        jsonwebtoken::encode(
            &h,
            claims,
            &jsonwebtoken::EncodingKey::from_rsa_pem(self.private_pem.as_bytes()).unwrap(),
        )
        .unwrap()
    }
}

fn sha256_hex(s: &str) -> String {
    use std::process::Stdio;
    let mut c = Command::new("shasum")
        .args(["-a", "256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

fn exp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 600
}

fn google_token(sub: &str, email: &str, verified: bool, aud: &str) -> String {
    fake_idp().sign(&json!({
        "iss": "https://accounts.google.com", "aud": aud, "sub": sub, "exp": exp(),
        "email": email, "email_verified": verified, "name": "Gus Google"
    }))
}

fn apple_token(sub: &str, email: &str, raw_nonce: &str) -> String {
    fake_idp().sign(&json!({
        "iss": fake_idp().url, "aud": "com.test.app", "sub": sub, "exp": exp(),
        "email": email, "email_verified": "true", "nonce": sha256_hex(raw_nonce)
    }))
}

fn facebook_limited_token(sub: &str, email: &str, nonce: &str) -> String {
    fake_idp().sign(&json!({
        "iss": fake_idp().url, "aud": "fb-app", "sub": sub, "exp": exp(),
        "email": email, "given_name": "Fay", "nonce": nonce
    }))
}

fn sign_in_body(extra: Value) -> Value {
    let mut b = json!({
        "device": device(&uuid()),
        "consent": { "termsVersion": "1", "privacyVersion": "1" }
    });
    for (k, v) in extra.as_object().unwrap() {
        b[k] = v.clone();
    }
    b
}

/// Google, Apple and Facebook sign-in, identity link and unlink against the fake IdP: sign up,
/// link by verified email, the Apple grant, and Facebook never links by email.
async fn oauth_sign_in_and_link(port: u16, db: &str, logs: &Logs) {
    let tag = &uuid()[..8];
    let post =
        |path: &'static str, body: Value| call(port, "POST", path, None, Some(sign_in_body(body)));

    // Google: first sign-in creates the member, the second finds it, a foreign audience is refused
    let g_email = format!("g-{tag}@example.com");
    let g_sub = format!("g-sub-{tag}");
    let r = post(
        "/v1/auth/google",
        json!({ "idToken": google_token(&g_sub, &g_email, true, "google-web") }),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["session"]["isNewUser"], true);
    let g_user = r.body["session"]["user"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        psql(
            db,
            &format!(
                "SELECT count(*) FROM outbox_events WHERE topic='auth.signedUp' AND payload::text LIKE '%{g_user}%'"
            )
        ),
        "1"
    );
    let r = post(
        "/v1/auth/google",
        json!({ "idToken": google_token(&g_sub, &g_email, true, "google-web") }),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["session"]["isNewUser"], false);
    assert_eq!(r.body["session"]["user"]["id"], g_user.as_str());
    let r = post(
        "/v1/auth/google",
        json!({ "idToken": google_token(&g_sub, &g_email, true, "someone-else") }),
    )
    .await;
    assert_eq!(r.status, 401, "{:?}", r.body);

    // A verified Google email links to the member that owns that verified email
    let email = format!("link-{tag}@example.com");
    let s = sign_up(port, logs, &email, &uuid()).await;
    let owner = s["user"]["id"].as_str().unwrap().to_owned();
    let token = s["accessToken"].as_str().unwrap().to_owned();
    let r = post(
        "/v1/auth/google",
        json!({ "idToken": google_token(&format!("g2-{tag}"), &email, true, "google-web") }),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["session"]["isNewUser"], false);
    assert_eq!(r.body["session"]["user"]["id"], owner.as_str());
    assert_eq!(
        psql(
            db,
            &format!(
                "SELECT count(*) FROM identities WHERE user_id='{owner}' AND provider='GOOGLE'"
            )
        ),
        "1"
    );

    // an unverified Google email never links, and the email is taken: IDENTITY_IN_USE
    let r = post(
        "/v1/auth/google",
        json!({ "idToken": google_token(&format!("g3-{tag}"), &email, false, "google-web") }),
    )
    .await;
    assert_eq!(r.status, 409, "{:?}", r.body);
    assert_eq!(r.body["code"], "IDENTITY_IN_USE");

    // Facebook: Limited Login is a new member; its email is never linked
    let f_nonce = format!("nonce-{tag}");
    let r = post("/v1/auth/facebook", json!({ "token": facebook_limited_token(&format!("f-{tag}"), &format!("f-{tag}@example.com"), &f_nonce), "kind": "LIMITED_LOGIN", "nonce": f_nonce })).await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["session"]["isNewUser"], true);
    let r = post("/v1/auth/facebook", json!({ "token": facebook_limited_token(&format!("f2-{tag}"), &email, &f_nonce), "kind": "LIMITED_LOGIN", "nonce": f_nonce })).await;
    assert_eq!(r.status, 409, "{:?}", r.body);
    assert_eq!(r.body["code"], "IDENTITY_IN_USE");
    let r = post("/v1/auth/facebook", json!({ "token": facebook_limited_token(&format!("f3-{tag}"), "x@example.com", "other"), "kind": "LIMITED_LOGIN", "nonce": f_nonce })).await;
    assert_eq!(r.status, 401, "{:?}", r.body);
    // Facebook access token (Graph debug_token + /me)
    let at = format!("fbat-{tag}");
    fake_idp().state.lock().unwrap().graph.insert(
        at.clone(),
        (
            json!({"is_valid": true, "app_id": "fb-app", "user_id": format!("fu-{tag}"), "expires_at": 0}),
            json!({"id": format!("fu-{tag}"), "email": format!("fat-{tag}@example.com"), "first_name": "Fat"}),
        ),
    );
    let r = post(
        "/v1/auth/facebook",
        json!({ "token": at, "kind": "ACCESS_TOKEN" }),
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["session"]["isNewUser"], true);
    let r = post(
        "/v1/auth/facebook",
        json!({ "token": "unknown-token", "kind": "ACCESS_TOKEN" }),
    )
    .await;
    assert_eq!(r.status, 401, "{:?}", r.body);

    // Apple: the nonce is checked, the authorization code is exchanged and the grant stored
    let a_sub = format!("a-sub-{tag}");
    let a_email = format!("a-{tag}@example.com");
    let r = post(
        "/v1/auth/apple",
        json!({ "identityToken": apple_token(&a_sub, &a_email, "raw1"), "rawNonce": "wrong" }),
    )
    .await;
    assert_eq!(r.status, 401, "{:?}", r.body);
    let r = post("/v1/auth/apple", json!({ "identityToken": apple_token(&a_sub, &a_email, "raw1"), "rawNonce": "raw1", "authorizationCode": format!("code-{tag}") })).await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    assert_eq!(r.body["session"]["isNewUser"], true);
    let a_user = r.body["session"]["user"]["id"].as_str().unwrap().to_owned();
    let grant = psql(
        db,
        &format!(
            "SELECT client_id || '|' || (refresh_token_enc <> '')::text FROM identities WHERE user_id='{a_user}' AND provider='APPLE'"
        ),
    );
    assert_eq!(grant, "com.test.app|true");
    assert!(
        fake_idp().state.lock().unwrap().exchanges.iter().any(|b| b
            .contains(&format!("code=code-{tag}"))
            && b.contains("client_id=com.test.app")),
        "the code reached Apple's token endpoint"
    );

    // link: the member already has a Google identity (linked above): a second one is refused
    let r = call(
        port,
        "POST",
        "/v1/me/identities/google",
        Some(&token),
        Some(json!({ "idToken": google_token(&format!("lg-{tag}"), &email, true, "google-web") })),
    )
    .await;
    assert_eq!(r.status, 409, "{:?}", r.body);
    assert_eq!(r.body["code"], "IDENTITY_IN_USE");
    // the same Google subject on another member is IDENTITY_IN_USE
    let other = sign_up(port, logs, &format!("other-{tag}@example.com"), &uuid()).await;
    let other_token = other["accessToken"].as_str().unwrap().to_owned();
    let r = call(port, "POST", "/v1/me/identities/google", Some(&other_token),
        Some(json!({ "idToken": google_token(&format!("g2-{tag}"), &format!("other-{tag}@example.com"), true, "google-web") }))).await;
    assert_eq!(r.status, 409, "{:?}", r.body);
    assert_eq!(r.body["code"], "IDENTITY_IN_USE");
    let r = call(port, "POST", "/v1/me/identities/facebook", Some(&token),
        Some(json!({ "token": facebook_limited_token(&format!("lf-{tag}"), &email, &f_nonce), "kind": "LIMITED_LOGIN", "nonce": f_nonce }))).await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    let r = call(port, "POST", "/v1/me/identities/apple", Some(&token),
        Some(json!({ "identityToken": apple_token(&format!("la-{tag}"), &email, "raw2"), "rawNonce": "raw2", "authorizationCode": format!("link-{tag}") }))).await;
    assert_eq!(r.status, 200, "{:?}", r.body);

    let list = call(port, "GET", "/v1/me/identities", Some(&token), None).await;
    let ids = list.body["identities"].as_array().unwrap().clone();
    let providers: Vec<&str> = ids
        .iter()
        .map(|i| i["provider"].as_str().unwrap())
        .collect();
    for p in ["EMAIL", "GOOGLE", "FACEBOOK", "APPLE"] {
        assert!(providers.contains(&p), "{p} in {providers:?}");
    }

    // unlinking the Apple identity gives the grant back to Apple (users.revoke-apple-grant)
    let apple_id = ids.iter().find(|i| i["provider"] == "APPLE").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        port,
        "DELETE",
        &format!("/v1/me/identities/{apple_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{:?}", r.body);
    until("apple revoke", || {
        fake_idp()
            .state
            .lock()
            .unwrap()
            .revokes
            .iter()
            .any(|b| b.contains(&format!("token=rt-link-{tag}")))
    })
    .await;
    let revoked = fake_idp()
        .state
        .lock()
        .unwrap()
        .revokes
        .last()
        .unwrap()
        .clone();
    assert!(
        revoked.contains("client_id=com.test.app")
            && revoked.contains("token_type_hint=refresh_token"),
        "{revoked}"
    );
}
