use bytes::Bytes;
use rb_game_host::{PortError, ReplayStore};
use rb_sim_netcode::MatchId;

/// M7 replaces it.
pub struct NoopReplayStore;

#[async_trait::async_trait]
impl ReplayStore for NoopReplayStore {
    async fn append(&self, _match_id: &MatchId, _chunk: Bytes) -> Result<(), PortError> {
        Ok(())
    }
    async fn finish(&self, _match_id: &MatchId) -> Result<(), PortError> {
        Ok(())
    }
}
