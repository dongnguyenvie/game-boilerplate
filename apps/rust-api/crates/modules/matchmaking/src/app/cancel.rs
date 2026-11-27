//! `DELETE /v1/matchmaking/requests/{id}`: queued only.

use rb_kernel_core::AppError;

use super::{UseCases, uuid_of};
use crate::domain::MatchmakingError;

impl UseCases {
    pub async fn cancel(&self, user_id: &str, id: &str) -> Result<(), AppError> {
        let user = uuid_of(user_id)?;
        let id = uuid_of(id)?;
        if self.store.cancel(self.db.conn(), id, user).await? {
            // No receiver (nobody holds a status request) is fine.
            let _ = self.settled.send([id].into());
            return Ok(());
        }
        match self.store.get(self.db.conn(), id, user).await? {
            Some(_) => Err(MatchmakingError::NotQueued.into()),
            None => Err(MatchmakingError::NotFound.into()),
        }
    }
}
