use rb_kernel_core::AppError;

use super::UseCases;
use crate::domain::{
    Caller, IssuedSession, Me, new_refresh_token, non_empty, refresh_hash, session_revoked,
};

impl UseCases {
    /// Rotates the refresh token; the session end does not move. An earlier token of the
    /// session revokes it (reuse detection); a revoked or expired session or an account that may
    /// not sign in is `SESSION_REVOKED`.
    pub async fn admin_refresh(
        &self,
        caller: &Caller,
        refresh_token: &str,
    ) -> Result<IssuedSession, AppError> {
        let hash = refresh_hash(refresh_token);
        let now = self.clock.now();
        let Some(s) = self
            .repo
            .session_by_refresh_hash(self.db.conn(), &hash)
            .await?
        else {
            return Err(session_revoked());
        };
        if s.refresh_token_hash != hash {
            // The previous token again: someone kept a copy, so the session ends (a failed revoke
            // is ignored).
            let _ = self.repo.revoke_session(self.db.conn(), &s.id, now).await;
            return Err(session_revoked());
        }
        let admin = self.repo.account(self.db.conn(), &s.admin_id).await?;
        let admin = match admin {
            Some(a) if s.revoked_at.is_none() && s.expires_at > now && a.active() => a,
            _ => return Err(session_revoked()),
        };
        let next = new_refresh_token();
        let rotated = self
            .repo
            .rotate_session(
                self.db.conn(),
                &s.id,
                &hash,
                &refresh_hash(&next),
                now,
                non_empty(&caller.ip).as_deref(),
                non_empty(&caller.user_agent).as_deref(),
            )
            .await?;
        if !rotated {
            return Err(session_revoked());
        }
        let (access, access_exp) = self.access_token(&admin.id, &s.id)?;
        Ok(IssuedSession {
            access_token: access,
            access_token_expires_at: access_exp,
            refresh_token: next,
            refresh_token_expires_at: s.expires_at,
            admin: Me::of(&admin),
            recovery_codes: Vec::new(),
        })
    }
}
