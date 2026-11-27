use bytes::Bytes;
use rb_game_room::{Outbox, OutboxError};
use tokio::sync::mpsc::{self, error::TrySendError};

/// `room::Outbox` over a bounded tokio channel to the session writer.
pub struct TokioOutbox(pub mpsc::Sender<Bytes>);

impl Outbox for TokioOutbox {
    fn try_send(&mut self, frame: Bytes) -> Result<(), OutboxError> {
        match self.0.try_send(frame) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(OutboxError::Full),
            Err(TrySendError::Closed(_)) => Err(OutboxError::Closed),
        }
    }
}
