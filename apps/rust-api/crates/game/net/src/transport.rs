use std::future::Future;
use std::net::SocketAddr;

use bytes::Bytes;

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("websocket: {0}")]
    Ws(String),
    #[error("handshake: {0}")]
    Handshake(String),
    #[error("timed out")]
    Timeout,
    #[error("closed")]
    Closed,
    /// A text frame or something else the protocol does not allow.
    #[error("protocol: {0}")]
    Protocol(&'static str),
}

pub trait Connection: Send + 'static {
    type Tx: ConnTx;
    type Rx: ConnRx;
    fn peer(&self) -> SocketAddr;
    fn split(self) -> (Self::Tx, Self::Rx);
}

pub trait ConnRx: Send + 'static {
    /// The next binary message; `None` = closed.
    fn recv(&mut self) -> impl Future<Output = Result<Option<Bytes>, NetError>> + Send;
}

pub trait ConnTx: Send + 'static {
    fn feed(&mut self, frame: Bytes) -> impl Future<Output = Result<(), NetError>> + Send;
    fn flush(&mut self) -> impl Future<Output = Result<(), NetError>> + Send;
    fn close(self, code: u16, reason: &'static str) -> impl Future<Output = ()> + Send;
    /// Unreliable datagrams (WebTransport, M11).
    fn datagram(&mut self) -> Option<&mut dyn DatagramTx> {
        None
    }
}

pub trait DatagramTx: Send {
    fn try_send(&mut self, frame: Bytes) -> Result<(), NetError>;
}

pub trait Listener: Send + 'static {
    type Conn: Connection;
    /// The next connection, handshake done.
    fn accept(&mut self) -> impl Future<Output = Result<Self::Conn, NetError>> + Send;
}
