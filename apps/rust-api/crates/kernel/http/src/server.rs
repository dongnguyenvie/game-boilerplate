//! [`serve`]: the HTTP server and the HTTP steps of the shutdown. On the signal `/readyz`
//! turns 503, the server keeps serving for `SHUTDOWN_DRAIN_MS`, then the graceful shutdown gets 40
//! % of what is left of `SHUTDOWN_TIMEOUT_MS`. The deadline is returned so `rb_app` runs the later
//! steps (hub, queue, the other components) inside the same budget.

use std::future::Future;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use hyper::Request;
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::Instant;
use tower::ServiceExt;

use crate::health::Readiness;

/// Share of what is left after the drain that HTTP (and the realtime hub) get.
pub const HTTP_SHARE: f64 = 0.4;

/// `SHUTDOWN_TIMEOUT_MS` and `SHUTDOWN_DRAIN_MS`.
#[derive(Debug, Clone, Copy)]
pub struct ShutdownBudget {
    /// The whole shutdown.
    pub timeout: Duration,
    /// How long the process keeps serving with `/readyz` at 503.
    pub drain: Duration,
}

impl ShutdownBudget {
    /// The budget of `cfg`.
    pub fn from_config(cfg: &rb_kernel_config::Config) -> Self {
        Self {
            timeout: cfg.limits.shutdown_timeout,
            drain: cfg.limits.shutdown_drain,
        }
    }
}

/// Resolves on SIGTERM or Ctrl-C.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(err = %e, "ctrl-c handler");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::error!(err = %e, "SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
}

/// Time a client has to send the request head, also bounding an idle keep-alive wait.
pub const READ_HEADER_TIMEOUT: Duration = Duration::from_secs(5);

/// Idle HTTP/2 connections are pinged every half of the idle timeout (120 s) and dropped when
/// the ping goes unanswered for the other half.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// The accept loop with the server timeouts; on `shutdown` it stops accepting and
/// waits for the open connections to finish. The write timeout is the request deadline of the
/// middleware stack (`REQUEST_TIMEOUT_MS`), which hyper has no connection setting for.
async fn run_server(
    listener: TcpListener,
    app: Router,
    mut shutdown: oneshot::Receiver<()>,
) -> std::io::Result<()> {
    let graceful = GracefulShutdown::new();
    loop {
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(pair) => pair,
                Err(e) => {
                    tracing::warn!(err = %e, "accept");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            _ = &mut shutdown => break,
        };
        let service =
            TowerToHyperService::new(app.clone().map_request(move |mut req: Request<Incoming>| {
                req.extensions_mut().insert(ConnectInfo(peer));
                req.map(Body::new)
            }));
        let mut builder = Builder::new(TokioExecutor::new());
        builder
            .http1()
            .timer(TokioTimer::new())
            .header_read_timeout(READ_HEADER_TIMEOUT);
        builder
            .http2()
            .timer(TokioTimer::new())
            .keep_alive_interval(Some(IDLE_TIMEOUT / 2))
            .keep_alive_timeout(IDLE_TIMEOUT / 2);
        let conn = builder.serve_connection_with_upgrades(TokioIo::new(stream), service);
        let conn = graceful.watch(conn.into_owned());
        tokio::spawn(async move {
            if let Err(e) = conn.await {
                tracing::debug!(err = %e, "connection");
            }
        });
    }
    graceful.shutdown().await;
    Ok(())
}

/// Serves `app` on `listener` until `signal`, then runs the HTTP shutdown steps. Returns the
/// deadline of the whole shutdown (`signal` time + `budget.timeout`); an error when the server
/// failed on its own (then no drain).
pub async fn serve(
    listener: TcpListener,
    app: Router,
    readiness: Readiness,
    budget: ShutdownBudget,
    signal: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<Instant> {
    let (started_tx, started_rx) = oneshot::channel::<Instant>();
    let (graceful_tx, graceful_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        signal.await;
        let deadline = Instant::now() + budget.timeout;
        tracing::info!("shutting down");
        readiness.stop();
        let _ = started_tx.send(deadline);
        if !budget.drain.is_zero() {
            tracing::info!(
                drain_ms = budget.drain.as_millis() as u64,
                "shutdown: draining, /readyz answers 503"
            );
            tokio::time::sleep(budget.drain).await;
        }
        let _ = graceful_tx.send(());
    });

    let server = run_server(listener, app, graceful_rx);
    tokio::pin!(server);
    tokio::pin!(started_rx);

    let deadline = tokio::select! {
        res = &mut server => {
            // The server stopped by itself: a listener failure.
            res?;
            return Ok(Instant::now());
        }
        deadline = &mut started_rx => deadline.unwrap_or_else(|_| Instant::now()),
    };

    // The drain runs while the server still serves; once it ends the graceful shutdown starts and
    // gets HTTP_SHARE of what is left.
    let drain_end = deadline - budget.timeout + budget.drain;
    tokio::select! {
        res = &mut server => { res?; return Ok(deadline); }
        () = tokio::time::sleep_until(drain_end) => {}
    }
    let left = deadline.saturating_duration_since(Instant::now());
    let http_budget = left.mul_f64(HTTP_SHARE);
    match tokio::time::timeout(http_budget, &mut server).await {
        Ok(res) => res?,
        Err(_) => tracing::warn!(
            budget_ms = http_budget.as_millis() as u64,
            "http shutdown: connections still open past the budget, dropped"
        ),
    }
    Ok(deadline)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::oneshot;
    use tokio::time::Instant;

    use super::{ShutdownBudget, serve};
    use crate::Readiness;
    use crate::testutil::{app_with, settings};

    async fn raw_get(addr: std::net::SocketAddr, path: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(
            format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    fn status_line(raw: &str) -> &str {
        raw.lines().next().unwrap_or("")
    }

    #[tokio::test]
    async fn drain_keeps_serving() {
        let rd = Readiness::default();
        let mut st = settings();
        st.request_timeout = Duration::ZERO;
        let app = app_with(&st, &rd);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        let budget = ShutdownBudget {
            timeout: Duration::from_secs(5),
            drain: Duration::from_millis(600),
        };
        let started = Instant::now();
        let server = tokio::spawn(serve(listener, app, rd.clone(), budget, async move {
            let _ = rx.await;
        }));

        assert!(status_line(&raw_get(addr, "/readyz").await).contains("200"));
        tx.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        // Draining: not ready, but the requests are still answered.
        assert!(status_line(&raw_get(addr, "/readyz").await).contains("503"));
        assert!(status_line(&raw_get(addr, "/v1/ping").await).contains("200"));
        assert!(!server.is_finished());

        let deadline = server.await.unwrap().unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(600),
            "the drain was cut short"
        );
        assert!(deadline > started);
    }

    #[tokio::test]
    async fn http_share_of_budget() {
        let rd = Readiness::default();
        let mut st = settings();
        st.request_timeout = Duration::ZERO;
        let app = app_with(&st, &rd);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        let budget = ShutdownBudget {
            timeout: Duration::from_secs(2),
            drain: Duration::ZERO,
        };
        let server = tokio::spawn(serve(listener, app, rd, budget, async move {
            let _ = rx.await;
        }));
        // A request that never finishes (the handler sleeps 10 s) holds a connection open.
        let mut hang = TcpStream::connect(addr).await.unwrap();
        hang.write_all(b"GET /v1/slow HTTP/1.1\r\nHost: t\r\n\r\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;

        let started = Instant::now();
        tx.send(()).unwrap();
        server.await.unwrap().unwrap();
        let took = started.elapsed();
        // 40 % of the 2 s left: about 800 ms, never the full budget.
        assert!(took >= Duration::from_millis(600), "{took:?}");
        assert!(took < Duration::from_millis(1500), "{took:?}");
        drop(hang);
    }
}
