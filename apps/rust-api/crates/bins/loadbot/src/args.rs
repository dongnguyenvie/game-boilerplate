//! The command line.

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use lexopt::prelude::*;

use crate::netem::NetEm;

pub const HELP: &str = "\
rb_bin_loadbot: headless bots over real WebSockets (docs/specs/server.md §5.11).

The node under test runs GAME_DIRECTORY=dev, GAME_DEV_MODE matching the scenario
(arena8 = 1, duel = 2, arena8-sync = 3, open = 4), GAME_TICKET_KEYS with the load bot kid and
GAME_ALLOW_LOADBOT_KEYS=true. Raise `ulimit -n` for large runs.

  --server URL        game node (default ws://127.0.0.1:7000/play)
  --admin URL         admin endpoint, e.g. http://127.0.0.1:7001/metrics (server numbers)
  --server-id ID      the node's GAME_SERVER_ID (required)
  --key BASE64        32-byte Ed25519 seed of the load bot key (or env LOADBOT_KEY)
  --kid N             its key id (default 250)
  --scenario NAME     arena8 | duel | arena8-sync | open (default arena8)
  --rooms N           rooms (ramp: the upper limit) (default 1)
  --ramp R            add R rooms per second until --rooms or the server budget breaks
  --step-every DUR    budget check period while ramping (default 10s, needs --admin)
  --duration DUR      run length (default 120s)
  --verify-bots K     K bots run the full client and check state hashes (default 0)
  --rematch           when a match ends, its bots join a fresh one (soak runs past the match length)
  --input KIND        random | circle | idle (default random)
  --seed N            match ids and inputs (default 1)
  --threads N         runtime threads (default: cores)
  --net-rtt MS        verify bots only: a TCP-like path with this round trip (default 0)
  --net-jitter MS     up to this much more each way (default 0)
  --net-loss PCT      % of messages each way resent by TCP: one RTT + 20 ms later, holding
                      the ones behind (default 0)
  --report PATH       write the JSON report here (default: stdout)
  --hdr-out PREFIX    also write PREFIX-rtt.hgrm and PREFIX-frame-gap.hgrm
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scenario {
    pub name: &'static str,
    /// The mode id the node must create.
    pub mode: u16,
    pub bots_per_room: u8,
}

const SCENARIOS: [Scenario; 4] = [
    Scenario {
        name: "arena8",
        mode: 1,
        bots_per_room: 8,
    },
    Scenario {
        name: "duel",
        mode: 2,
        bots_per_room: 2,
    },
    Scenario {
        name: "arena8-sync",
        mode: 3,
        bots_per_room: 8,
    },
    // The drop-in room (docs/specs/open-room.md): every bot takes a slot over.
    Scenario {
        name: "open",
        mode: 4,
        bots_per_room: 8,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Random,
    Circle,
    Idle,
}

#[derive(Clone, Debug)]
pub struct Args {
    pub server: String,
    pub admin: Option<String>,
    pub server_id: String,
    pub key: [u8; 32],
    pub kid: u8,
    pub scenario: Scenario,
    pub rooms: u32,
    /// Rooms per second.
    pub ramp: Option<f64>,
    pub step_every: Duration,
    pub duration: Duration,
    pub verify_bots: u32,
    pub rematch: bool,
    pub input: InputKind,
    pub seed: u64,
    pub threads: Option<usize>,
    pub report: Option<PathBuf>,
    pub hdr_out: Option<String>,
    /// The path in front of the verify bots.
    pub net: NetEm,
}

/// `90`, `90s`, `2m`, `500ms`.
fn duration(s: &str) -> Result<Duration, String> {
    let (number, unit_ms) = if let Some(n) = s.strip_suffix("ms") {
        (n, 1)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1000)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60_000)
    } else {
        (s, 1000)
    };
    number
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0)
        .map(|n| Duration::from_millis(n.saturating_mul(unit_ms)))
        .ok_or_else(|| format!("bad duration {s:?}"))
}

fn seed32(s: &str) -> Result<[u8; 32], String> {
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .ok()
        .and_then(|raw| raw.try_into().ok())
        // The value is a secret: it is not echoed.
        .ok_or_else(|| "--key: want 32 bytes in base64".to_owned())
}

/// `150` or `150ms`, in µs.
fn millis(name: &str, s: &str) -> Result<u64, String> {
    let ms: f64 = number(name, s.trim_end_matches("ms"))?;
    if !(ms.is_finite() && (0.0..=10_000.0).contains(&ms)) {
        return Err(format!("--{name}: want 0..=10000 ms"));
    }
    Ok((ms * 1000.0) as u64)
}

fn number<T: std::str::FromStr>(name: &str, s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("--{name}: bad value {s:?}"))
}

/// `Ok(None)`: help was asked for.
pub fn parse() -> Result<Option<Args>, String> {
    let mut a = Args {
        server: "ws://127.0.0.1:7000/play".to_owned(),
        admin: None,
        server_id: String::new(),
        key: [0; 32],
        kid: 250,
        scenario: SCENARIOS[0],
        rooms: 1,
        ramp: None,
        step_every: Duration::from_secs(10),
        duration: Duration::from_secs(120),
        verify_bots: 0,
        rematch: false,
        input: InputKind::Random,
        seed: 1,
        threads: None,
        report: None,
        hdr_out: None,
        net: NetEm::default(),
    };
    let mut key = None;
    let mut p = lexopt::Parser::from_env();
    let err = |e: lexopt::Error| e.to_string();
    while let Some(arg) = p.next().map_err(err)? {
        let name = match arg {
            Short('h') | Long("help") => return Ok(None),
            Long("rematch") => {
                a.rematch = true;
                continue;
            }
            Long(name) => name.to_owned(),
            other => return Err(other.unexpected().to_string()),
        };
        let v = p.value().map_err(err)?.string().map_err(err)?;
        match name.as_str() {
            "server" => a.server = v,
            "admin" => a.admin = Some(v),
            "server-id" => a.server_id = v,
            "key" => key = Some(v),
            "kid" => a.kid = number("kid", &v)?,
            "scenario" => {
                a.scenario = SCENARIOS
                    .into_iter()
                    .find(|s| s.name == v)
                    .ok_or_else(|| format!("--scenario: unknown {v:?}"))?;
            }
            "rooms" => a.rooms = number("rooms", &v)?,
            "ramp" => {
                let r: f64 = number("ramp", v.trim_end_matches("/s"))?;
                if !(r.is_finite() && r > 0.0) {
                    return Err("--ramp: want a rate above 0".to_owned());
                }
                a.ramp = Some(r);
            }
            "step-every" => a.step_every = duration(&v)?,
            "duration" => a.duration = duration(&v)?,
            "verify-bots" => a.verify_bots = number("verify-bots", &v)?,
            "input" => {
                a.input = match v.as_str() {
                    "random" => InputKind::Random,
                    "circle" => InputKind::Circle,
                    "idle" => InputKind::Idle,
                    _ => return Err(format!("--input: unknown {v:?}")),
                };
            }
            "seed" => a.seed = number("seed", &v)?,
            "threads" => a.threads = Some(number("threads", &v)?),
            "report" => a.report = Some(PathBuf::from(v)),
            "hdr-out" => a.hdr_out = Some(v),
            "net-rtt" => a.net.rtt_us = millis("net-rtt", &v)?,
            "net-jitter" => a.net.jitter_us = millis("net-jitter", &v)?,
            "net-loss" => {
                let pct: f64 = number("net-loss", v.trim_end_matches('%'))?;
                if !(pct.is_finite() && (0.0..=100.0).contains(&pct)) {
                    return Err("--net-loss: want 0..=100".to_owned());
                }
                a.net.loss_bp = (pct * 100.0).round() as u64;
            }
            _ => return Err(format!("unknown option --{name}")),
        }
    }
    let key = key
        .or_else(|| std::env::var("LOADBOT_KEY").ok())
        .ok_or("--key (or LOADBOT_KEY) is required")?;
    a.key = seed32(&key)?;
    if a.server_id.is_empty() {
        return Err("--server-id is required".to_owned());
    }
    if a.rooms == 0 {
        return Err("--rooms: at least 1".to_owned());
    }
    Ok(Some(a))
}
