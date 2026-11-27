//! Local play without the API: any match id is a match of `GAME_DEV_MODE` on this node with an
//! open roster. Refused in production (`GameConfig::validate`).

use std::time::Duration;

use rb_game_host::{MatchSpec, OpenRoom, PortError, RoomDirectory, ServerStatus};
use rb_sim_netcode::MatchId;

pub struct DevDirectory {
    pub server_id: String,
    pub mode: u16,
}

/// FNV-1a: a stable seed per match id.
fn seed(id: &[u8; 16]) -> u64 {
    id.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[async_trait::async_trait]
impl RoomDirectory for DevDirectory {
    async fn match_spec(&self, id: &MatchId) -> Result<Option<MatchSpec>, PortError> {
        Ok(Some(MatchSpec {
            match_id: *id,
            mode: self.mode,
            seed: seed(&id.0),
            server_id: self.server_id.clone(),
            roster: Vec::new(),
            // The roster is open, so no slot is known to be free for a bot.
            bots: 0,
            created_unix_ms: 0,
        }))
    }

    async fn heartbeat(&self, _s: &ServerStatus, _ttl: Duration) -> Result<(), PortError> {
        Ok(())
    }

    async fn open_room(
        &self,
        _id: &MatchId,
        _room: Option<&OpenRoom>,
        _ttl: Duration,
    ) -> Result<(), PortError> {
        Ok(())
    }
}
