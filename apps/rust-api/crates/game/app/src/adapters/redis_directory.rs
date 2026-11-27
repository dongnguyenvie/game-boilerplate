//! The directory in the shared cache (Redis in practice): JSON DTOs from
//! `rb_game_ticket::directory`, written by the API (matches) and by this node (heartbeat).

use std::sync::Arc;
use std::time::Duration;

use rb_game_host::{MatchSpec, OpenRoom, PortError, RoomDirectory, ServerStatus};
use rb_game_ticket::directory::{
    MatchSpecDto, OpenRoomDto, ServerStatusDto, match_key, open_room_key, server_key,
};
use rb_infra_cache::Cache;
use rb_sim_netcode::MatchId;

pub struct CacheDirectory(pub Arc<dyn Cache>);

pub(crate) fn id_str(id: &[u8; 16]) -> String {
    uuid::Uuid::from_bytes(*id).hyphenated().to_string()
}

fn parse_id(s: &str) -> Result<[u8; 16], PortError> {
    uuid::Uuid::parse_str(s)
        .map(|u| *u.as_bytes())
        .map_err(|_| PortError::BadData(format!("bad uuid {s:?}")))
}

fn from_dto(d: MatchSpecDto) -> Result<MatchSpec, PortError> {
    let mut roster = Vec::with_capacity(d.roster.len());
    for r in &d.roster {
        roster.push((r.slot, parse_id(&r.user_id)?));
    }
    Ok(MatchSpec {
        match_id: MatchId(parse_id(&d.match_id)?),
        mode: d.mode,
        seed: d.seed,
        server_id: d.server_id,
        roster,
        bots: d.bots,
        created_unix_ms: d.created_unix_ms,
    })
}

#[async_trait::async_trait]
impl RoomDirectory for CacheDirectory {
    async fn match_spec(&self, id: &MatchId) -> Result<Option<MatchSpec>, PortError> {
        let raw = self
            .0
            .get(&match_key(&id_str(&id.0)))
            .await
            .map_err(|e| PortError::Unavailable(e.to_string()))?;
        let Some(raw) = raw else { return Ok(None) };
        let dto: MatchSpecDto =
            serde_json::from_slice(&raw).map_err(|e| PortError::BadData(e.to_string()))?;
        from_dto(dto).map(Some)
    }

    async fn heartbeat(&self, s: &ServerStatus, ttl: Duration) -> Result<(), PortError> {
        let dto = ServerStatusDto {
            server_id: s.server_id.clone(),
            region: s.region.clone(),
            public_url: s.public_url.clone(),
            proto: s.proto,
            rooms: s.rooms,
            capacity: s.capacity,
            players: s.players,
            draining: s.draining,
            updated_unix_ms: s.unix_ms,
        };
        let json = serde_json::to_vec(&dto).map_err(|e| PortError::BadData(e.to_string()))?;
        self.0
            .set(&server_key(&s.server_id), &json, ttl)
            .await
            .map_err(|e| PortError::Unavailable(e.to_string()))
    }

    async fn open_room(
        &self,
        id: &MatchId,
        room: Option<&OpenRoom>,
        ttl: Duration,
    ) -> Result<(), PortError> {
        let key = open_room_key(&id_str(&id.0));
        let r = match room {
            Some(r) => {
                let dto = OpenRoomDto {
                    seats: r.seats,
                    ended: r.ended,
                    updated_unix_ms: r.unix_ms,
                };
                let json =
                    serde_json::to_vec(&dto).map_err(|e| PortError::BadData(e.to_string()))?;
                self.0.set(&key, &json, ttl).await
            }
            None => self.0.delete(&[&key]).await,
        };
        r.map_err(|e| PortError::Unavailable(e.to_string()))
    }
}
