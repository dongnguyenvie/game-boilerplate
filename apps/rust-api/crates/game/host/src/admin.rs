//! Minimal HTTP/1.1 (D7): `GET /metrics`, `/healthz`, `/readyz`. No HTTP crate.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::state::HostState;

const REQ_MAX: usize = 4096;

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
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (status, ctype, body) = match (method, path) {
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
    };
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).await?;
    s.write_all(body.as_bytes()).await?;
    s.shutdown().await
}
