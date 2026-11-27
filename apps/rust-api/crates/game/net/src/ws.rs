//! WebSocket over TCP (tokio-tungstenite). Binary frames only.

use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};

use crate::transport::{ConnRx, ConnTx, Connection, Listener, NetError};

#[derive(Clone, Debug)]
pub struct WsConfig {
    pub bind: SocketAddr,
    /// The upgrade path (`/play`).
    pub path: String,
    /// Empty = any origin (dev).
    pub allowed_origins: Vec<String>,
    pub handshake_timeout: Duration,
    pub max_message: usize,
    pub write_buffer: usize,
    pub max_write_buffer: usize,
}

impl WsConfig {
    pub fn new(bind: SocketAddr) -> Self {
        Self {
            bind,
            path: "/play".to_owned(),
            allowed_origins: Vec::new(),
            handshake_timeout: Duration::from_secs(5),
            max_message: 1024,
            write_buffer: 16 * 1024,
            max_write_buffer: 256 * 1024,
        }
    }

    fn ws_config(&self) -> WebSocketConfig {
        WebSocketConfig::default()
            .max_message_size(Some(self.max_message))
            .max_frame_size(Some(self.max_message))
            .write_buffer_size(self.write_buffer)
            .max_write_buffer_size(self.max_write_buffer.max(self.write_buffer + 1))
    }
}

pub struct WsListener {
    tcp: TcpListener,
    cfg: WsConfig,
    pending: tokio::task::JoinSet<Result<WsConn, NetError>>,
}

impl WsListener {
    pub async fn bind(cfg: WsConfig) -> Result<Self, NetError> {
        let tcp = TcpListener::bind(cfg.bind).await?;
        Ok(Self {
            tcp,
            cfg,
            pending: tokio::task::JoinSet::new(),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, NetError> {
        Ok(self.tcp.local_addr()?)
    }
}

/// Checks the path and the Origin during the upgrade.
struct Check {
    path: String,
    origins: Vec<String>,
}

impl tokio_tungstenite::tungstenite::handshake::server::Callback for Check {
    fn on_request(self, req: &Request, resp: Response) -> Result<Response, ErrorResponse> {
        let deny = |code: StatusCode| {
            let mut r = ErrorResponse::new(None);
            *r.status_mut() = code;
            r
        };
        if req.uri().path() != self.path {
            return Err(deny(StatusCode::NOT_FOUND));
        }
        if !self.origins.is_empty() {
            let origin = req
                .headers()
                .get("origin")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !self.origins.iter().any(|o| o == origin) {
                return Err(deny(StatusCode::FORBIDDEN));
            }
        }
        Ok(resp)
    }
}

async fn handshake(tcp: TcpStream, peer: SocketAddr, cfg: WsConfig) -> Result<WsConn, NetError> {
    tcp.set_nodelay(true)?;
    let check = Check {
        path: cfg.path.clone(),
        origins: cfg.allowed_origins.clone(),
    };
    let fut = tokio_tungstenite::accept_hdr_async_with_config(tcp, check, Some(cfg.ws_config()));
    let ws = tokio::time::timeout(cfg.handshake_timeout, fut)
        .await
        .map_err(|_| NetError::Timeout)?
        .map_err(|e| NetError::Handshake(e.to_string()))?;
    Ok(WsConn { ws, peer })
}

impl Listener for WsListener {
    type Conn = WsConn;

    async fn accept(&mut self) -> Result<WsConn, NetError> {
        loop {
            tokio::select! {
                r = self.tcp.accept() => {
                    let (tcp, peer) = r?;
                    let cfg = self.cfg.clone();
                    self.pending.spawn(handshake(tcp, peer, cfg));
                }
                Some(done) = self.pending.join_next(), if !self.pending.is_empty() => {
                    match done {
                        Ok(Ok(conn)) => return Ok(conn),
                        Ok(Err(e)) => tracing::debug!(error = %e, "ws handshake failed"),
                        Err(e) => tracing::debug!(error = %e, "ws handshake task failed"),
                    }
                }
            }
        }
    }
}

pub struct WsConn {
    ws: WebSocketStream<TcpStream>,
    peer: SocketAddr,
}

pub struct WsTx(SplitSink<WebSocketStream<TcpStream>, Message>);
pub struct WsRx(SplitStream<WebSocketStream<TcpStream>>);

impl Connection for WsConn {
    type Tx = WsTx;
    type Rx = WsRx;

    fn peer(&self) -> SocketAddr {
        self.peer
    }

    fn split(self) -> (WsTx, WsRx) {
        let (tx, rx) = self.ws.split();
        (WsTx(tx), WsRx(rx))
    }
}

fn ws_err(e: tokio_tungstenite::tungstenite::Error) -> NetError {
    use tokio_tungstenite::tungstenite::Error as E;
    match e {
        E::ConnectionClosed | E::AlreadyClosed => NetError::Closed,
        E::Io(e) => NetError::Io(e),
        e => NetError::Ws(e.to_string()),
    }
}

impl ConnRx for WsRx {
    async fn recv(&mut self) -> Result<Option<Bytes>, NetError> {
        loop {
            match self.0.next().await {
                None => return Ok(None),
                Some(Err(e)) => {
                    return match ws_err(e) {
                        NetError::Closed => Ok(None),
                        e => Err(e),
                    };
                }
                Some(Ok(Message::Binary(b))) => return Ok(Some(b)),
                Some(Ok(Message::Close(_))) => return Ok(None),
                // Answered by tungstenite.
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Text(_))) => return Err(NetError::Protocol("text frame")),
            }
        }
    }
}

impl ConnTx for WsTx {
    async fn feed(&mut self, frame: Bytes) -> Result<(), NetError> {
        self.0.feed(Message::Binary(frame)).await.map_err(ws_err)
    }

    async fn flush(&mut self) -> Result<(), NetError> {
        self.0.flush().await.map_err(ws_err)
    }

    async fn close(mut self, code: u16, reason: &'static str) {
        let frame = CloseFrame {
            code: CloseCode::from(code),
            reason: Utf8Bytes::from_static(reason),
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            self.0.send(Message::Close(Some(frame))),
        )
        .await;
        let _ = self.0.close().await;
    }
}
