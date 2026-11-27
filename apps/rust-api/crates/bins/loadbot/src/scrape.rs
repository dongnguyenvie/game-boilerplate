//! The node's `/metrics`: a plain HTTP GET over TCP and the few lines the report needs.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Duration, timeout};

const TIMEOUT: Duration = Duration::from_secs(5);
const BODY_MAX: u64 = 4 << 20;

/// Percentiles are the worst shard of the node's last metrics period; counters are summed.
#[derive(Clone, Copy, Debug, Default)]
pub struct ServerNumbers {
    pub step_p99_us: u64,
    pub publish_p99_us: u64,
    pub lateness_p99_us: u64,
    /// Since the node started.
    pub ticks_dropped: u64,
    pub outbox_drops: u64,
    pub rooms: u64,
    pub shards: u32,
}

/// `http://host:port/metrics` → (`host:port`, `/metrics`).
fn split_url(url: &str) -> Result<(&str, &str), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or("--admin: want an http:// URL")?;
    Ok(match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, "/metrics"),
    })
}

async fn get(url: &str) -> Result<String, String> {
    let (host, path) = split_url(url)?;
    let mut socket = TcpStream::connect(host).await.map_err(|e| e.to_string())?;
    let request = format!("GET {path} HTTP/1.1\r\nhost: {host}\r\nconnection: close\r\n\r\n");
    socket
        .write_all(request.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut response = String::new();
    socket
        .take(BODY_MAX)
        .read_to_string(&mut response)
        .await
        .map_err(|e| e.to_string())?;
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or("no HTTP response body")?;
    if !head.starts_with("HTTP/1.1 200") {
        return Err(head.lines().next().unwrap_or("bad response").to_owned());
    }
    Ok(body.to_owned())
}

pub fn parse(text: &str) -> ServerNumbers {
    let mut n = ServerNumbers::default();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let Some((series, value)) = line.rsplit_once(' ') else {
            continue;
        };
        let Ok(value) = value.parse::<u64>() else {
            continue;
        };
        let (name, labels) = series.split_once('{').unwrap_or((series, ""));
        let p99 = labels.contains("quantile=\"0.99\"");
        match name {
            "game_tick_step_us" if p99 => n.step_p99_us = n.step_p99_us.max(value),
            "game_tick_publish_us" if p99 => n.publish_p99_us = n.publish_p99_us.max(value),
            "game_tick_lateness_us" if p99 => n.lateness_p99_us = n.lateness_p99_us.max(value),
            "game_ticks_dropped_total" => n.ticks_dropped += value,
            "game_outbox_drops_total" => n.outbox_drops += value,
            "game_rooms" => {
                n.rooms += value;
                n.shards += 1;
            }
            _ => {}
        }
    }
    n
}

pub async fn scrape(url: &str) -> Result<ServerNumbers, String> {
    let body = timeout(TIMEOUT, get(url))
        .await
        .map_err(|_| "timed out".to_owned())??;
    let numbers = parse(&body);
    if numbers.shards == 0 {
        return Err("no game_rooms series in the response".to_owned());
    }
    Ok(numbers)
}
