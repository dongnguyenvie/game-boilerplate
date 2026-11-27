//! What the game node needs from the outside (§16.3). Adapters live in `rb_game_app`.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use rb_game_room::MatchResult;
use rb_game_ticket::JoinClaims;
use rb_sim_netcode::{MatchId, RejectCode};

#[derive(Debug, thiserror::Error)]
pub enum PortError {
    #[error("unavailable: {0}")]
    Unavailable(String),
    #[error("bad data: {0}")]
    BadData(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchSpec {
    pub match_id: MatchId,
    pub mode: u16,
    pub seed: u64,
    pub server_id: String,
    pub roster: Vec<(u8, [u8; 16])>,
    /// Bit i: slot i is a bot for the whole match (D11).
    pub bots: u8,
    pub created_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerStatus {
    pub server_id: String,
    pub region: String,
    pub public_url: String,
    pub proto: u16,
    pub rooms: u32,
    pub capacity: u32,
    pub players: u32,
    pub draining: bool,
    pub unix_ms: u64,
}

pub trait JoinVerifier: Send + Sync {
    fn verify(&self, ticket: &[u8], now_unix_ms: u64) -> Result<JoinClaims, RejectCode>;
}

/// An open room as the API sees it (`docs/specs/open-room.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenRoom {
    /// Bit i: a human holds slot i (`RoomEffect::Seats`).
    pub seats: u8,
    pub ended: bool,
    pub unix_ms: u64,
}

#[async_trait::async_trait]
pub trait RoomDirectory: Send + Sync {
    async fn match_spec(&self, id: &MatchId) -> Result<Option<MatchSpec>, PortError>;
    async fn heartbeat(&self, s: &ServerStatus, ttl: Duration) -> Result<(), PortError>;
    /// Writes the seats of open room `id` with `ttl`; `None` removes them (the room closed).
    async fn open_room(
        &self,
        id: &MatchId,
        room: Option<&OpenRoom>,
        ttl: Duration,
    ) -> Result<(), PortError>;
}

/// At-least-once, idempotent by `match_id`.
#[async_trait::async_trait]
pub trait MatchResultSink: Send + Sync {
    async fn record(&self, r: &MatchResult) -> Result<(), PortError>;
}

/// Declared now, used in M7.
#[async_trait::async_trait]
pub trait ReplayStore: Send + Sync {
    async fn append(&self, match_id: &MatchId, chunk: Bytes) -> Result<(), PortError>;
    async fn finish(&self, match_id: &MatchId) -> Result<(), PortError>;
}

#[derive(Clone)]
pub struct Providers {
    pub verifier: Arc<dyn JoinVerifier>,
    pub directory: Arc<dyn RoomDirectory>,
    pub results: Arc<dyn MatchResultSink>,
    pub replays: Arc<dyn ReplayStore>,
    pub unix_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}
