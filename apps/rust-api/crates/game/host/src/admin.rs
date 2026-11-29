//! Minimal HTTP/1.1 (D7): `GET /metrics`, `/healthz`, `/readyz`. No HTTP crate.
//! With [`DebugLogs`] set (agent debug builds, `docs/debug.md`), also `/debug/logs`, `/debug/rooms`
//! and `/debug/desyncs`.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::state::HostState;

const REQ_MAX: usize = 4096;
/// `/debug/logs` returns at most this many records per call (`limit` lowers it).
const LOGS_MAX: usize = 1000;

/// The log ring behind `/debug/logs`, set by the composition root of a debug build.
pub trait DebugLogs: Send + Sync {
    /// The JSON body: records after `since` containing `q`, at most `limit`.
    fn logs_json(&self, since: u64, q: Option<&str>, limit: usize) -> String;
}

/// `%XX` and `+` of a query value.
fn decode(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => match v
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                Some(x) => {
                    out.push(x);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn param(query: &str, key: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('=').or(Some((kv, ""))))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| decode(v))
}

fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn rooms_json(h: &HostState) -> String {
    let mut o = String::with_capacity(512);
    o.push_str("{\"server_id\":");
    json_str(&mut o, &h.server_id);
    o.push_str(",\"region\":");
    json_str(&mut o, &h.region);
    let _ = write!(
        o,
        ",\"draining\":{},\"directory_ok\":{},\"sessions\":{},\"rooms\":{},\"capacity\":{},\"shards\":[",
        h.draining.get(),
        h.directory_ok.load(Ordering::Relaxed),
        h.metrics.sessions.load(Ordering::Relaxed),
        h.rooms(),
        h.capacity(),
    );
    for (i, s) in h.shards.iter().enumerate() {
        let _ = write!(
            o,
            "{}{{\"index\":{i},\"rooms\":{},\"max_rooms\":{}}}",
            if i > 0 { "," } else { "" },
            s.rooms.load(Ordering::Relaxed),
            s.max_rooms
        );
    }
    o.push_str("],\"matches\":[");
    for (i, (id, shard)) in h.router.live().iter().enumerate() {
        let _ = write!(
            o,
            "{}{{\"match_id\":\"{id}\",\"shard\":{shard}}}",
            if i > 0 { "," } else { "" }
        );
    }
    o.push_str("]}\n");
    o
}

pub(crate) async fn bind(addr: SocketAddr) -> std::io::Result<TcpListener> {
    TcpListener::bind(addr).await
}

pub(crate) async fn serve(
    l: TcpListener,
    h: Arc<HostState>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            c = l.accept() => match c {
                Ok((s, _)) => {
                    let h = h.clone();
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(Duration::from_secs(5), one(s, &h)).await;
                    });
                }
                Err(e) => tracing::warn!(error = %e, "admin accept failed"),
            },
            _ = stop.changed() => if *stop.borrow() { return },
        }
    }
}

async fn one(mut s: TcpStream, h: &HostState) -> std::io::Result<()> {
    let mut buf = [0u8; REQ_MAX];
    let mut n = 0;
    while n < REQ_MAX {
        let r = s.read(&mut buf[n..]).await?;
        if r == 0 {
            break;
        }
        n += r;
        if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let line = buf[..n].split(|&b| b == b'\r').next().unwrap_or_default();
    let line = std::str::from_utf8(line).unwrap_or("");
    let mut parts = line.split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (status, ctype, body) = match (method, path, &h.debug) {
        ("GET", "/debug/logs", Some(d)) => {
            let since = param(query, "since")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let limit = param(query, "limit")
                .and_then(|v| v.parse().ok())
                .map_or(LOGS_MAX, |n: usize| n.min(LOGS_MAX));
            let q = param(query, "q").filter(|q| !q.is_empty());
            (
                "200 OK",
                "application/json",
                d.logs_json(since, q.as_deref(), limit),
            )
        }
        ("GET", "/debug/rooms", Some(_)) => ("200 OK", "application/json", rooms_json(h)),
        ("GET", "/debug/desyncs", Some(_)) => {
            let m = param(query, "match_id").filter(|m| !m.is_empty());
            ("200 OK", "application/json", h.desyncs.json(m.as_deref()))
        }
        _ => match (method, path) {
            ("GET", "/metrics") => ("200 OK", "text/plain; version=0.0.4", h.metrics.render()),
            ("GET", "/healthz") => ("200 OK", "text/plain", "ok\n".to_owned()),
            ("GET", "/readyz") => {
                if h.draining.get() {
                    (
                        "503 Service Unavailable",
                        "text/plain",
                        "draining\n".to_owned(),
                    )
                } else if !h.directory_ok.load(Ordering::Relaxed) {
                    (
                        "503 Service Unavailable",
                        "text/plain",
                        "directory unreachable\n".to_owned(),
                    )
                } else {
                    ("200 OK", "text/plain", "ready\n".to_owned())
                }
            }
            ("GET", _) => ("404 Not Found", "text/plain", "not found\n".to_owned()),
            _ => (
                "405 Method Not Allowed",
                "text/plain",
                "method not allowed\n".to_owned(),
            ),
        },
    };
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).await?;
    s.write_all(body.as_bytes()).await?;
    s.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_decoded() {
        let q = "since=12&q=room%20started&limit=5&flag";
        assert_eq!(param(q, "since").as_deref(), Some("12"));
        assert_eq!(param(q, "q").as_deref(), Some("room started"));
        assert_eq!(param(q, "flag").as_deref(), Some(""));
        assert_eq!(param(q, "none"), None);
        assert_eq!(decode("a+b%2Fc%zz%4"), "a b/c%zz%4");
    }

    #[test]
    fn json_strings_are_escaped() {
        let mut s = String::new();
        json_str(&mut s, "a\"b\\c\n");
        assert_eq!(s, r#""a\"b\\c\u000a""#);
    }
}
