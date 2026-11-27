use rb_game_host::{MatchResultSink, PortError};
use rb_game_room::MatchResult;

use super::redis_directory::id_str;

/// M5/M6: results go to the log. `QueueResultSink` (M7) replaces it.
pub struct LogResultSink;

#[async_trait::async_trait]
impl MatchResultSink for LogResultSink {
    async fn record(&self, r: &MatchResult) -> Result<(), PortError> {
        tracing::info!(
            match_id = %id_str(&r.match_id.0),
            mode = r.mode,
            end_tick = r.end_tick,
            aborted = r.aborted,
            winner = ?r.winner,
            scores = ?r.scores,
            "match result"
        );
        Ok(())
    }
}
