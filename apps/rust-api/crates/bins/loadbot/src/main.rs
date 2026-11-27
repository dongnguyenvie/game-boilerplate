//! `rb_bin_loadbot`: headless bots over real WebSockets that load a game node and report
//! HdrHistogram latencies (`docs/specs/server.md` §5.11).

mod args;
mod bot;
mod input;
mod netem;
mod report;
mod scenario;
mod scrape;
mod stats;
mod verify;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rb_game_ticket::TicketSigner;

use crate::bot::RunContext;

fn main() -> ExitCode {
    let args = match args::parse() {
        Ok(Some(a)) => a,
        Ok(None) => {
            print!("{}", args::HELP);
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("loadbot: {e}\n\n{}", args::HELP);
            return ExitCode::from(2);
        }
    };
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.enable_all();
    if let Some(n) = args.threads {
        builder.worker_threads(n.max(1));
    }
    let runtime = match builder.build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("loadbot: runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let run_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let ctx = Arc::new(RunContext {
        signer: TicketSigner::from_seed(args.kid, &args.key),
        run_id,
        epoch: Instant::now(),
        args: args.clone(),
    });
    let result = runtime.block_on(scenario::run(ctx));

    let json = report::json(args.scenario, &result);
    let mut written = match &args.report {
        Some(path) => std::fs::write(path, &json),
        None => {
            print!("{json}");
            Ok(())
        }
    };
    if let Some(prefix) = &args.hdr_out {
        let sum = &result.totals.sum;
        for (name, histogram) in [("rtt", &sum.rtt_us), ("frame-gap", &sum.frame_gap_us)] {
            written = written.and(std::fs::write(
                format!("{prefix}-{name}.hgrm"),
                report::hgrm(histogram),
            ));
        }
    }
    if let Err(e) = written {
        eprintln!("loadbot: writing the report: {e}");
        return ExitCode::FAILURE;
    }
    let totals = &result.totals;
    if let Some(code) = totals.first_reject {
        eprintln!(
            "loadbot: {} joins rejected (first: {})",
            totals.rejects,
            code.name()
        );
    }
    if totals.wrong_mode > 0 {
        eprintln!(
            "loadbot: the node created another mode: set GAME_DEV_MODE={}",
            args.scenario.mode
        );
    }
    // A run in which no frame ever arrived measured nothing.
    if totals.sum.frames == 0 {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
