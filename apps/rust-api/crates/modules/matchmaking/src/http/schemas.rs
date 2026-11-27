//! Shapes shared by several operations.

use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use crate::app::MatchTicket;

// A join ticket for a game server.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchTicketBody {
    match_id: String,
    // The game server's WebSocket URL.
    server_url: String,
    // The player slot in the match (0-based).
    slot: u8,
    // Base64url; sent in the netcode Hello.
    ticket: String,
    ticket_expires_at: DateTime<Utc>,
}

impl From<MatchTicket> for MatchTicketBody {
    fn from(t: MatchTicket) -> Self {
        Self {
            match_id: t.match_id.hyphenated().to_string(),
            server_url: t.server_url,
            slot: t.slot,
            ticket: t.ticket,
            ticket_expires_at: t.expires_at,
        }
    }
}
