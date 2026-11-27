//! Fixed or ramp: add rooms (each a fresh match with one bot per slot) until `--rooms`, and
//! with `--ramp` until the server budget breaks.

use std::sync::Arc;

use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{Duration, Instant, MissedTickBehavior, interval, sleep_until, timeout};

use crate::bot::{self, CONNECT_TIMEOUT, RunContext, Seat};
use crate::scrape::{ServerNumbers, scrape};
use crate::stats::{BotStats, Totals};
use crate::verify;

/// Rooms per second without `--ramp`: a join burst of every room at once would measure the
/// admission queue instead.
const FIXED_RATE: f64 = 50.0;
/// The ramp stop rule (§5.11): step + publish p99 and lateness p99, µs.
const TICK_BUDGET_US: u64 = 500;
const LATENESS_BUDGET_US: u64 = 500;

pub struct RunResult {
    pub totals: Totals,
    pub elapsed: Duration,
    pub rooms: u32,
    pub verify_bots: u32,
    /// The path in front of the verify bots.
    pub net: crate::netem::NetEm,
    /// The most rooms at a budget check that passed (`None`: never checked, or never passed).
    pub stable_rooms: Option<u32>,
    pub budget_broken: Option<String>,
    /// The numbers of the last passing check, else of the last check.
    pub server: Option<ServerNumbers>,
}

#[derive(Default)]
struct Budget {
    dropped_at_start: u64,
    outbox_at_start: u64,
    stable_rooms: Option<u32>,
    stable: Option<ServerNumbers>,
    last: Option<ServerNumbers>,
    broken: Option<String>,
}

impl Budget {
    fn check(&mut self, mut n: ServerNumbers, rooms: u32) {
        n.ticks_dropped = n.ticks_dropped.saturating_sub(self.dropped_at_start);
        n.outbox_drops = n.outbox_drops.saturating_sub(self.outbox_at_start);
        let tick = n.step_p99_us + n.publish_p99_us;
        let why = if tick > TICK_BUDGET_US {
            Some(format!(
                "step + publish p99 {tick} us > {TICK_BUDGET_US} us"
            ))
        } else if n.lateness_p99_us > LATENESS_BUDGET_US {
            Some(format!(
                "lateness p99 {} us > {LATENESS_BUDGET_US} us",
                n.lateness_p99_us
            ))
        } else if n.ticks_dropped > 0 {
            Some(format!("{} ticks dropped", n.ticks_dropped))
        } else {
            None
        };
        eprintln!(
            "loadbot: rooms {rooms} (node {}) step p99 {} us, publish p99 {} us, lateness p99 {} us, dropped {}",
            n.rooms, n.step_p99_us, n.publish_p99_us, n.lateness_p99_us, n.ticks_dropped
        );
        self.last = Some(n);
        match why {
            // Dropped ticks are counted from the start: once broken, always broken.
            Some(why) => {
                self.broken.get_or_insert(why);
            }
            None if self.broken.is_none() => {
                self.stable_rooms = Some(self.stable_rooms.unwrap_or(0).max(rooms));
                self.stable = Some(n);
            }
            None => {}
        }
    }
}

pub async fn run(ctx: Arc<RunContext>) -> RunResult {
    let args = &ctx.args;
    let mut budget = Budget::default();
    if let Some(url) = &args.admin {
        match scrape(url).await {
            Ok(n) => {
                budget.dropped_at_start = n.ticks_dropped;
                budget.outbox_at_start = n.outbox_drops;
            }
            Err(e) => eprintln!("loadbot: scrape failed: {e}"),
        }
    }

    let (stop_tx, stop_rx) = watch::channel(false);
    let mut bots: JoinSet<BotStats> = JoinSet::new();
    let mut rooms = 0u32;
    let mut verify_bots = 0u32;
    let started = Instant::now();
    let end = started + args.duration;
    let rate = args.ramp.unwrap_or(FIXED_RATE);
    let mut spawner = interval(Duration::from_secs_f64(1.0 / rate.clamp(0.001, 10_000.0)));
    spawner.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut checker = interval(args.step_every);
    checker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // The first tick of an interval is immediate.
    checker.tick().await;
    let stop_signal = tokio::signal::ctrl_c();
    tokio::pin!(stop_signal);

    loop {
        tokio::select! {
            _ = sleep_until(end) => break,
            _ = &mut stop_signal => break,
            _ = spawner.tick(), if rooms < args.rooms => {
                let per_room = args.scenario.bots_per_room;
                for slot in 0..per_room {
                    let seat = Seat {
                        room: rooms,
                        slot,
                        generation: 0,
                    };
                    // Verify bots spread over the rooms: slot 0 of each first.
                    let rank = u64::from(slot) * u64::from(args.rooms) + u64::from(rooms);
                    if rank < u64::from(args.verify_bots) {
                        verify_bots += 1;
                        bots.spawn(verify::run(ctx.clone(), seat, stop_rx.clone()));
                    } else {
                        bots.spawn(bot::run(ctx.clone(), seat, stop_rx.clone()));
                    }
                }
                rooms += 1;
            }
            _ = checker.tick() => {
                let Some(url) = &args.admin else {
                    eprintln!("loadbot: rooms {rooms}, bots {}", bots.len());
                    continue;
                };
                match scrape(url).await {
                    Ok(n) => budget.check(n, rooms),
                    Err(e) => eprintln!("loadbot: scrape failed: {e}"),
                }
                if args.ramp.is_some() && budget.broken.is_some() {
                    break;
                }
            }
        }
    }
    let elapsed = started.elapsed();

    // A last look while the load is still on.
    if let Some(url) = &args.admin
        && budget.last.is_none()
        && let Ok(n) = scrape(url).await
    {
        budget.check(n, rooms);
    }
    let _ = stop_tx.send(true);
    let mut totals = Totals::default();
    let collect = async {
        while let Some(done) = bots.join_next().await {
            match done {
                Ok(stats) => totals.add(&stats),
                Err(e) => eprintln!("loadbot: a bot task failed: {e}"),
            }
        }
    };
    if timeout(CONNECT_TIMEOUT * 3, collect).await.is_err() {
        eprintln!("loadbot: some bots did not stop; they are not in the report");
    }

    RunResult {
        totals,
        elapsed,
        rooms,
        verify_bots,
        net: args.net,
        stable_rooms: budget.stable_rooms,
        budget_broken: budget.broken,
        server: budget.stable.or(budget.last),
    }
}
