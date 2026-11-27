//! `report.json`, written by hand (no JSON crate in game bins), and the HdrHistogram
//! percentile distributions.

use std::fmt::Write as _;

use hdrhistogram::Histogram;

use crate::args::Scenario;
use crate::scenario::RunResult;
use crate::stats::{Lost, Totals};

fn optional<T: ToString>(v: Option<T>) -> String {
    v.map_or_else(|| "null".to_owned(), |v| v.to_string())
}

fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `{"closed": 2, ...}`: only the reasons seen.
fn disconnect_reasons(t: &Totals) -> String {
    let seen: Vec<String> = Lost::ALL
        .iter()
        .zip(t.drops)
        .filter(|(_, n)| *n > 0)
        .map(|(d, n)| format!("\"{}\": {n}", d.name()))
        .collect();
    format!("{{{}}}", seen.join(", "))
}

/// kbit/s per bot, averaged over the time the bots were joined.
fn kbps(bytes: u64, joined_us: u64) -> f64 {
    if joined_us == 0 {
        0.0
    } else {
        bytes as f64 * 8_000.0 / joined_us as f64
    }
}

pub fn json(scenario: Scenario, r: &RunResult) -> String {
    let t = &r.totals;
    let s = &t.sum;
    let at = |h: &Histogram<u32>, q: f64| h.value_at_quantile(q).to_string();
    let server = match r.server {
        None => "null".to_owned(),
        Some(n) => {
            let per_core = r
                .stable_rooms
                .map(|rooms| format!("{:.1}", f64::from(rooms) / f64::from(n.shards.max(1))));
            format!(
                "{{\n    \"step_p99_us\": {},\n    \"publish_p99_us\": {},\n    \"lateness_p99_us\": {},\n    \"ticks_dropped\": {},\n    \"outbox_drops\": {},\n    \"shards\": {},\n    \"rooms_per_core\": {}\n  }}",
                n.step_p99_us,
                n.publish_p99_us,
                n.lateness_p99_us,
                n.ticks_dropped,
                n.outbox_drops,
                n.shards,
                optional(per_core),
            )
        }
    };
    let c = &s.client;
    let secs = c.joined_us as f64 / 1e6;
    let per_s = |n: u64| {
        if secs > 0.0 {
            format!("{:.2}", n as f64 / secs)
        } else {
            "null".to_owned()
        }
    };
    let net = r.net;
    let client = format!(
        "{{\n    \"net_rtt_ms\": {},\n    \"net_jitter_ms\": {},\n    \"net_loss_pct\": {},\n    \"stalls_per_s\": {},\n    \"rollbacks_per_s\": {},\n    \"mean_rollback_ticks\": {},\n    \"max_depth\": {},\n    \"snaps\": {},\n    \"frozen_pct\": {},\n    \"freezes_per_min\": {},\n    \"input_delay\": {},\n    \"window\": {}\n  }}",
        net.rtt_us / 1000,
        net.jitter_us / 1000,
        net.loss_bp as f64 / 100.0,
        per_s(c.stalls),
        per_s(c.rollbacks),
        if c.rollbacks > 0 {
            format!("{:.1}", c.rollback_ticks as f64 / c.rollbacks as f64)
        } else {
            "0".to_owned()
        },
        c.max_depth,
        c.snaps,
        if c.joined_us > 0 {
            format!("{:.2}", c.frozen_us as f64 * 100.0 / c.joined_us as f64)
        } else {
            "null".to_owned()
        },
        if secs > 0.0 {
            format!("{:.1}", c.freezes as f64 * 60.0 / secs)
        } else {
            "null".to_owned()
        },
        c.input_delay,
        c.window,
    );
    let fields: [(&str, String); 24] = [
        ("scenario", quoted(scenario.name)),
        ("duration_s", format!("{:.1}", r.elapsed.as_secs_f64())),
        ("rooms", r.rooms.to_string()),
        ("stable_rooms", optional(r.stable_rooms)),
        (
            "budget_broken",
            r.budget_broken
                .as_deref()
                .map_or_else(|| "null".to_owned(), quoted),
        ),
        ("bots", t.bots.to_string()),
        ("verify_bots", r.verify_bots.to_string()),
        ("rtt_p50_us", at(&s.rtt_us, 0.5)),
        ("rtt_p99_us", at(&s.rtt_us, 0.99)),
        ("frame_gap_p50_us", at(&s.frame_gap_us, 0.5)),
        ("frame_gap_p99_us", at(&s.frame_gap_us, 0.99)),
        ("frames", s.frames.to_string()),
        ("tick_gaps", s.tick_gaps.to_string()),
        ("kbps_in", format!("{:.1}", kbps(s.bytes_in, s.joined_us))),
        ("kbps_out", format!("{:.1}", kbps(s.bytes_out, s.joined_us))),
        ("disconnects", t.disconnects.to_string()),
        ("disconnect_reasons", disconnect_reasons(t)),
        ("rejects", t.rejects.to_string()),
        ("wrong_mode", t.wrong_mode.to_string()),
        ("match_ended", t.ended.to_string()),
        ("decode_errors", s.decode_errors.to_string()),
        ("resyncs", s.resyncs.to_string()),
        ("desyncs", s.desyncs.to_string()),
        ("client", client),
    ];
    let mut out = String::from("{\n");
    for (name, value) in fields {
        let _ = writeln!(out, "  \"{name}\": {value},");
    }
    let _ = write!(out, "  \"server\": {server}\n}}\n");
    out
}

/// The `.hgrm` percentile distribution the HdrHistogram plotters read (values in µs).
pub fn hgrm(h: &Histogram<u32>) -> String {
    let mut out = String::from("       Value   Percentile   TotalCount 1/(1-Percentile)\n\n");
    let mut total = 0u64;
    for v in h.iter_quantiles(5) {
        total += v.count_since_last_iteration();
        let q = v.quantile_iterated_to();
        let _ = write!(
            out,
            "{:12.3} {q:.12} {total:10}",
            v.value_iterated_to() as f64
        );
        let _ = if q < 1.0 {
            writeln!(out, " {:14.2}", 1.0 / (1.0 - q))
        } else {
            writeln!(out)
        };
    }
    let _ = writeln!(
        out,
        "#[Mean = {:.3}, StdDeviation = {:.3}]\n#[Max = {}, Total count = {}]",
        h.mean(),
        h.stdev(),
        h.max(),
        h.len()
    );
    out
}
