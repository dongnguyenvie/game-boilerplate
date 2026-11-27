//! [`run`]: one process, one shutdown.
//!
//! Boot: the deploy refusals, the [`Runtime`], the modules, the job registry (every module's
//! jobs, schedules and listeners, then the outbox sweep), then the roles: the queue workers and
//! the events relay when `role.worker`, HTTP when `role.http`.
//!
//! Shutdown on SIGTERM / Ctrl-C, within `SHUTDOWN_TIMEOUT_MS`:
//! 1. `/readyz` answers 503 and HTTP keeps serving for `SHUTDOWN_DRAIN_MS` (HTTP role only);
//! 2. HTTP closes within [`HTTP_SHARE`] of what is left;
//! 3. the queue workers finish their running jobs within [`QUEUE_SHARE`] of what is left, then the
//!    relay stops;
//! 4. the rest (analytics, pubsub, cache, database) closes by the deadline.
//!
//! The bins drive [`run`] through [`block_on`], whose runtime waits at most [`BLOCKING_GRACE`] for
//! blocking tasks still running (a password hash, an image resize) instead of until they end: the
//! process always exits.

use std::sync::Arc;

use rb_infra_events::{RELAY_INTERVAL, Relay, register_sweep};
use rb_infra_queue::{JobRegistry, WorkerConfig};
use rb_kernel_config::Config;
use rb_kernel_http::server::HTTP_SHARE;
use rb_kernel_http::{HttpSettings, Readiness, ReadyCheck, ShutdownBudget, serve, shutdown_signal};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::drivers::step;
use crate::ready::{CacheCheck, DbCheck};
use crate::{AppRunError, Role, Runtime, check_deploy, modules};

/// Share of what is left of the shutdown the queue workers get to finish running jobs.
pub const QUEUE_SHARE: f64 = 0.7;

/// Jobs one process runs at once.
const WORKER_CONCURRENCY: usize = 4;

/// How long the runtime waits for blocking tasks once [`block_on`]'s future has returned.
pub const BLOCKING_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// Runs `fut` on a new multi-thread runtime, then shuts the runtime down within
/// [`BLOCKING_GRACE`]: a blocking task cannot be cancelled, and a plain `#[tokio::main]` waits for
/// every one of them, so a burst of hashes could keep a stopped process alive for minutes.
pub fn block_on<T>(fut: impl std::future::Future<Output = T>) -> std::io::Result<T> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let out = rt.block_on(fut);
    rt.shutdown_timeout(BLOCKING_GRACE);
    Ok(out)
}

/// Runs the process in `role` until SIGTERM / Ctrl-C, then shuts it down in the steps above.
pub async fn run(cfg: Config, role: Role) -> Result<(), AppRunError> {
    check_deploy(&cfg, role.worker)?;
    let budget = ShutdownBudget::from_config(&cfg);
    let rt = Runtime::build(cfg).await?;
    let mods = modules::build(&rt.deps)?;
    modules::check_mail_templates(&mods, rt.deps.mail.renderer())?;
    tracing::info!(
        modules = mods.len(),
        http = role.http,
        worker = role.worker,
        "boot"
    );

    // Every process routes the listeners on the outbox; only the worker role runs them.
    let mut registry = JobRegistry::new();
    for m in &mods {
        m.jobs(&mut registry, &*rt.outbox)?;
    }
    register_sweep(
        &mut registry,
        Arc::clone(&rt.outbox),
        Arc::clone(&rt.deps.clock),
    )?;

    // The port is bound before any worker or the relay starts: a taken port fails the boot at
    // once, with no batch in flight on a database that may not answer.
    let port = rt.deps.config.http.port;
    let listener = if role.http {
        match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
            Ok(l) => Some(l),
            Err(e) => {
                rt.close(Instant::now() + budget.timeout).await;
                return Err(AppRunError::Http(e));
            }
        }
    } else {
        None
    };

    let (stop_tx, stop_rx) = watch::channel(false);
    tokio::spawn(async move {
        shutdown_signal().await;
        let _ = stop_tx.send(true);
    });

    let worker = if role.worker {
        let after_http = budget
            .timeout
            .saturating_sub(budget.drain)
            .mul_f64(1.0 - HTTP_SHARE);
        let workers = rt.queue.start(
            registry,
            WorkerConfig {
                concurrency: WORKER_CONCURRENCY,
                shutdown_timeout: after_http.mul_f64(QUEUE_SHARE),
            },
        )?;
        let relay = Relay::new(Arc::clone(&rt.outbox), RELAY_INTERVAL).start();
        tracing::info!("workers, schedules and events relay running");
        Some((workers, relay))
    } else {
        drop(registry);
        None
    };

    let mut failure = None;
    let deadline = if let Some(listener) = listener {
        let settings = HttpSettings::from_config(&rt.deps.config);
        let checks: Vec<Arc<dyn ReadyCheck>> = vec![
            Arc::new(DbCheck(rt.deps.db.clone())),
            Arc::new(CacheCheck(Arc::clone(&rt.deps.cache))),
        ];
        let readiness = Readiness::new(checks);
        let routers = mods.iter().map(|m| m.router()).collect();
        let (app, _doc) = rb_kernel_http::build(&settings, routers, &readiness);
        tracing::info!(port, "listening");
        match serve(listener, app, readiness, budget, stopped(stop_rx.clone())).await {
            Ok(deadline) => deadline,
            Err(e) => {
                failure = Some(AppRunError::Http(e));
                Instant::now() + budget.timeout
            }
        }
    } else {
        stopped(stop_rx).await;
        tracing::info!("shutting down");
        Instant::now() + budget.timeout
    };

    if let Some((workers, relay)) = worker {
        let left = deadline.saturating_duration_since(Instant::now());
        let queue_deadline = Instant::now() + left.mul_f64(QUEUE_SHARE);
        step("queue", queue_deadline, async {
            workers.shutdown().await;
            Ok::<(), String>(())
        })
        .await;
        relay
            .shutdown(deadline.saturating_duration_since(Instant::now()))
            .await;
    }
    drop(mods);
    rt.close(deadline).await;
    tracing::info!("stopped");
    failure.map_or(Ok(()), Err)
}

/// Resolves once the shutdown signal fired.
async fn stopped(mut rx: watch::Receiver<bool>) {
    let _ = rx.wait_for(|stop| *stop).await;
}

// The tests of `run` are in `tests/run.rs`: they send SIGTERM to their own process, so they run
// as one sequential integration test instead of unit tests beside the other threads.

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::{Duration, Instant};

    use super::{BLOCKING_GRACE, block_on};

    #[test]
    fn block_on_does_not_wait_for_a_running_blocking_task() {
        let started = Instant::now();
        let out = block_on(async {
            // a hash that is still running when the process stops
            drop(tokio::task::spawn_blocking(|| {
                std::thread::sleep(Duration::from_secs(30))
            }));
            tokio::time::sleep(Duration::from_millis(20)).await;
            7
        })
        .unwrap();
        assert_eq!(out, 7);
        assert!(
            started.elapsed() < BLOCKING_GRACE + Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }
}
