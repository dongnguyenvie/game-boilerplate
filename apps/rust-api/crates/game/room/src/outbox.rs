use bytes::Bytes;

/// A session's send queue, as seen by the room. `try_send` `Ok` means delivered (D2).
pub trait Outbox: Send {
    fn try_send(&mut self, frame: Bytes) -> Result<(), OutboxError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxError {
    Full,
    Closed,
}
