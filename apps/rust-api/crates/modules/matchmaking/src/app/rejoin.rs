//! `POST /v1/matchmaking/matches/{match_id}/ticket`: a new ticket for a roster member. In an open
//! match the slot may have gone to someone else since (`join_open::rejoin_open`).

use rb_kernel_core::AppError;

use super::{MatchTicket, UseCases, uuid_of};
use crate::domain::MatchmakingError;

impl UseCases {
    pub async fn rejoin(&self, user_id: &str, match_id: &str) -> Result<MatchTicket, AppError> {
        let user = uuid_of(user_id)?;
        let match_id =
            uuid_of(match_id).map_err(|_| AppError::from(MatchmakingError::MatchNotLive))?;
        if let Some(t) = self.rejoin_open(user, match_id).await? {
            return Ok(t);
        }
        let m = self
            .store
            .slot_in(self.db.conn(), match_id, user)
            .await?
            .filter(|m| m.match_status == "live")
            .ok_or(MatchmakingError::MatchNotLive)?;
        Ok(self.ticket_for(user, &m))
    }
}
