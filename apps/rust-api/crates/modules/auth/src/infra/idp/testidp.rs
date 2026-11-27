//! A fake identity provider for the unit tests: a local HTTP server that answers a JWKS
//! document and signs RS256 test tokens with the matching key. The RSA pair is generated once per
//! process with `openssl`.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};

struct Pair {
    private_pem: String,
    modulus: String,
}

fn pair() -> &'static Pair {
    static PAIR: OnceLock<Pair> = OnceLock::new();
    PAIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("rb-3-11-idp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("k.pem");
        let k = key.to_str().unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("openssl").args(args).output().unwrap();
            assert!(out.status.success(), "openssl {args:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        run(&[
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
            k,
        ]);
        let hex = run(&["rsa", "-in", k, "-noout", "-modulus"]);
        let hex = hex.trim().trim_start_matches("Modulus=");
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let private_pem = std::fs::read_to_string(&key).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        Pair {
            private_pem,
            modulus: URL_SAFE_NO_PAD.encode(bytes),
        }
    })
}

/// The running fake provider.
pub(crate) struct FakeIdp {
    /// The JWKS endpoint.
    pub url: String,
    /// How many times the JWKS was requested.
    pub hits: Arc<AtomicUsize>,
    /// `false` makes the server answer 503.
    pub up: Arc<AtomicBool>,
}

impl FakeIdp {
    /// Starts the server; the JWKS lists the pair under every `kid` of `kids`.
    pub fn start(kids: &[&str]) -> Self {
        let keys: Vec<Value> = kids
            .iter()
            .map(|kid| json!({"kty": "RSA", "kid": kid, "alg": "RS256", "use": "sig", "n": pair().modulus, "e": "AQAB"}))
            .collect();
        let body = json!({ "keys": keys }).to_string();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/jwks", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let up = Arc::new(AtomicBool::new(true));
        let (h, u) = (hits.clone(), up.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                h.fetch_add(1, Ordering::SeqCst);
                let reply = if u.load(Ordering::SeqCst) {
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()
                };
                let _ = s.write_all(reply.as_bytes());
            }
        });
        Self { url, hits, up }
    }

    /// An RS256 token with `kid` and `claims`.
    pub fn sign(&self, kid: &str, claims: &Value) -> String {
        self.sign_with(Algorithm::RS256, kid, claims)
    }

    /// A token with the given header algorithm (HS256 signs with a throwaway secret).
    pub fn sign_with(&self, alg: Algorithm, kid: &str, claims: &Value) -> String {
        let mut h = Header::new(alg);
        h.kid = Some(kid.to_owned());
        let key = if alg == Algorithm::HS256 {
            EncodingKey::from_secret(b"secret")
        } else {
            EncodingKey::from_rsa_pem(pair().private_pem.as_bytes()).unwrap()
        };
        jsonwebtoken::encode(&h, claims, &key).unwrap()
    }
}

/// Seconds since the epoch plus `d`.
pub(crate) fn in_secs(d: i64) -> i64 {
    chrono::Utc::now().timestamp() + d
}

/// A fake HTTP provider that answers by route (Graph, Apple token endpoint): `handler` gets the
/// method, the path with its query and the body, and answers a status and a JSON body.
pub(crate) struct FakeRoutes {
    /// The base URL (`http://127.0.0.1:<port>`).
    pub url: String,
    /// `"METHOD path?query body"` of every request, in order.
    pub seen: Arc<std::sync::Mutex<Vec<String>>>,
}

impl FakeRoutes {
    pub fn start(
        handler: impl Fn(&str, &str, &str) -> (u16, String) + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                // read the head, then the body by content-length
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    raw.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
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
                    } else if n == 0 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let mut first = head.lines().next().unwrap_or_default().split_whitespace();
                let (method, path) = (
                    first.next().unwrap_or_default(),
                    first.next().unwrap_or_default(),
                );
                log.lock().unwrap().push(format!("{method} {path} {body}"));
                let (status, out) = handler(method, path, body);
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
                let _ = s.write_all(reply.as_bytes());
            }
        });
        Self { url, seen }
    }
}
