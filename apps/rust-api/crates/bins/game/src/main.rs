//! `rb_bin_game`: one game server node (`docs/specs/server.md` §5.8).
//! Build for production with `cargo build -p rb_bin_game --profile game-release`.

mod alloc;
mod os;
mod panic;

use std::process::ExitCode;
use std::sync::Arc;

use rb_game_app::GameConfig;

fn runtime(name: &'static str, threads: usize) -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .thread_name(name)
        .on_thread_start(os::io_thread_start)
        .enable_all()
        .build()
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn main() -> ExitCode {
    let cfg = match GameConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("game: {e}");
            return ExitCode::from(2);
        }
    };
    let _sentry = match rb_game_app::observe::init(&cfg) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("game: {e}");
            return ExitCode::from(2);
        }
    };
    panic::install();
    let (io, side) = match (
        runtime("game-io", cfg.io_threads),
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(cfg.side_threads)
            .thread_name("game-side")
            .enable_all()
            .build(),
    ) {
        (Ok(io), Ok(side)) => (io, side),
        (Err(e), _) | (_, Err(e)) => {
            tracing::error!(error = %e, "runtime");
            return ExitCode::FAILURE;
        }
    };
    let result = io.block_on(async {
        let (mut host, providers) = rb_game_app::build(&cfg).await.map_err(|e| e.to_string())?;
        let cores = Arc::new(core_affinity::get_core_ids().unwrap_or_default());
        let hooks = os::OsHooks {
            pin_cores: cfg.pin_cores,
            sched_fifo: cfg.sched_fifo,
            reserved: cfg.io_threads + cfg.side_threads + 1,
        };
        for s in &mut host.shards {
            s.on_thread_start = Some(os::thread_start_hook(hooks, cores.clone()));
        }
        tracing::info!(
            server_id = %cfg.server_id,
            shards = host.shards.len(),
            io = cfg.io_threads,
            side = cfg.side_threads,
            "game node starting"
        );
        let rt = rb_game_host::Runtimes {
            io: tokio::runtime::Handle::current(),
            side: side.handle().clone(),
        };
        rb_game_host::run(host, providers, rt, shutdown_signal())
            .await
            .map_err(|e| e.to_string())
    });
    side.shutdown_timeout(std::time::Duration::from_secs(2));
    io.shutdown_timeout(std::time::Duration::from_secs(2));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "game node failed");
            ExitCode::FAILURE
        }
    }
}
