use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use rb_sim_netcode::{Inbound, Reject, SessionId, TickTimeline};

/// What a session gets once its Hello is accepted.
pub struct Admitted {
    pub session: SessionId,
    pub input: rtrb::Producer<Inbound>,
    pub outbox: tokio::sync::mpsc::Receiver<Bytes>,
    pub timeline: Arc<TickTimeline>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The client sent `Leave` or closed the socket.
    ClientLeft,
    /// The room dropped the outbox (match over, kicked, replaced).
    RoomClosed,
    Idle,
    Protocol,
    WriteTimeout,
    Io,
    Shutdown,
}

pub trait Admission: Send + Sync + 'static {
    /// Verifies the Hello, finds or creates the room, enqueues the join. `Err` → the Reject is
    /// sent and the socket closed.
    fn admit(
        &self,
        hello: &[u8],
        peer: SocketAddr,
    ) -> impl Future<Output = Result<Admitted, Reject>> + Send;
    fn closed(&self, session: SessionId, why: CloseReason);
    /// A message was rejected (metrics); default no-op.
    fn rejected(&self, _r: &Reject) {}
}
