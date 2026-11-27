//! The use cases, one per file, on the ports of [`ports`].

mod cancel;
mod enqueue;
mod form_matches;
mod join_open;
mod poll;
pub mod ports;
mod rejoin;

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rb_game_ticket::TICKET_EXPIRY_MS;
use rb_kernel_core::{AppError, Clock};
use rb_kernel_db::Db;
use rb_kernel_http::{GuardState, Guards};
use tokio::sync::broadcast;
use uuid::Uuid;

pub use self::enqueue::Enqueued;
pub use self::ports::{
    MatchSpecWriter, MatchedSlot, NewMatch, NewRequest, OpenMatch, OpenSeats, OwnedSlot,
    PickedServer, Queued, RequestStore, RequestView, ServerPicker, TicketMinter,
};
use crate::domain::MatchmakingError;

/// A ticket for one match.
#[derive(Debug, Clone)]
pub struct MatchTicket {
    pub match_id: Uuid,
    pub server_url: String,
    pub slot: u8,
    pub ticket: String,
    pub expires_at: DateTime<Utc>,
}

/// The components every use case shares.
pub struct UseCases {
    pub(crate) store: Arc<dyn RequestStore>,
    pub(crate) picker: Arc<dyn ServerPicker>,
    pub(crate) specs: Arc<dyn MatchSpecWriter>,
    pub(crate) minter: Arc<dyn TicketMinter>,
    pub(crate) open: Arc<dyn OpenSeats>,
    pub(crate) db: Db,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) guards: Arc<Guards>,
    pub(crate) production: bool,
    /// `MATCHMAKING_FILL_WAIT_MS`.
    pub(crate) fill_wait: Duration,
    /// The ids of requests that left the queue in this process (matched or cancelled): it wakes
    /// their held status requests.
    pub(crate) settled: broadcast::Sender<Arc<[Uuid]>>,
}

/// Settled batches a slow waiter may fall behind before it just reads its request again.
const SETTLED_BUFFER: usize = 256;

impl GuardState for UseCases {
    fn guards(&self) -> &Guards {
        &self.guards
    }
}

pub(crate) fn uuid_of(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| MatchmakingError::NotFound.into())
}

impl UseCases {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Arc<dyn RequestStore>,
        picker: Arc<dyn ServerPicker>,
        specs: Arc<dyn MatchSpecWriter>,
        minter: Arc<dyn TicketMinter>,
        open: Arc<dyn OpenSeats>,
        db: Db,
        clock: Arc<dyn Clock>,
        guards: Arc<Guards>,
        production: bool,
        fill_wait: Duration,
    ) -> Self {
        Self {
            store,
            picker,
            specs,
            minter,
            open,
            db,
            clock,
            guards,
            production,
            fill_wait,
            settled: broadcast::Sender::new(SETTLED_BUFFER),
        }
    }

    /// A fresh 30 s ticket for a slot of a live match.
    pub(crate) fn ticket_for(&self, user: Uuid, m: &MatchedSlot) -> MatchTicket {
        let now = self.clock.now();
        let exp_ms = now.timestamp_millis().max(0) as u64 + TICKET_EXPIRY_MS;
        let expires_at = DateTime::from_timestamp_millis(exp_ms as i64).unwrap_or(now);
        let signing = Instant::now();
        let ticket = self
            .minter
            .mint(m.match_id, user, m.slot, &m.server_id, exp_ms);
        tracing::debug!(
            match_id = %m.match_id,
            sign_us = signing.elapsed().as_micros() as u64,
            "ticket signed"
        );
        MatchTicket {
            match_id: m.match_id,
            server_url: m.server_url.clone(),
            slot: m.slot,
            ticket,
            expires_at,
        }
    }
}
