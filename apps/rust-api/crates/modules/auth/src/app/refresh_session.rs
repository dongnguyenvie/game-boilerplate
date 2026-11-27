use std::time::Duration;

use rb_infra_ratelimit::Rule;
use rb_infra_security::sha256_hex;
use rb_kernel_core::AppError;
use rb_mod_auth_port::{AuthPayload, ClientMeta};

use super::UseCases;
use crate::domain::{
    PUBLIC_RATE_WINDOW, PUBLIC_REFRESH_RATE_LIMIT, Session, assert_sign_in_allowed, hash_token,
    new_opaque_token, non_empty, session_revoked, to_auth_user,
};

impl UseCases {
    /// Counts a public `refreshSession` call of the client address (100 per 10 minutes): the wait
    /// before the next allowed call when refused. A limiter error lets the call through (fail
    /// open).
    pub async fn refresh_retry_after(&self, ip: &str) -> Option<Duration> {
        let key = format!("rl:member.refreshSession:ip:{}", sha256_hex(ip.as_bytes()));
        let rule = Rule {
            limit: PUBLIC_REFRESH_RATE_LIMIT,
            window: PUBLIC_RATE_WINDOW,
        };
        match self.limiter.allow(&key, rule).await {
            Ok(o) if !o.allowed => Some(o.retry_after),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "auth: refresh rate limit skipped");
                None
            }
        }
    }

    /// Rotates the refresh token: an earlier token of the session revokes it (reuse
    /// detection); a revoked or expired session, another device or a member who may not sign in is
    /// refused.
    pub async fn refresh_session(
        &self,
        refresh_token: &str,
        device_id: &str,
        meta: &ClientMeta,
    ) -> Result<AuthPayload, AppError> {
        let hash = hash_token(refresh_token);
        let Some(session) = self
            .repo
            .find_session_by_refresh_hash(self.db.conn(), &hash)
            .await?
        else {
            return Err(session_revoked());
        };
        let now = self.clock.now();
        if session.refresh_token_hash != hash {
            self.repo
                .revoke_session(self.db.conn(), &session.id, now)
                .await?;
            self.forget_now(vec![session.id]).await;
            return Err(session_revoked());
        }
        if session.revoked_at.is_some()
            || session.expires_at <= now
            || session.device_id != device_id
        {
            return Err(session_revoked());
        }
        let Some(member) = self.members.find(self.db.conn(), &session.user_id).await? else {
            return Err(session_revoked());
        };
        assert_sign_in_allowed(&member, now)?;
        let next = new_opaque_token();
        let rotated = Session {
            refresh_token_hash: hash_token(&next),
            expires_at: now + self.settings.refresh_ttl,
            last_used_at: now,
            ip: non_empty(&meta.ip),
            user_agent: non_empty(&meta.user_agent),
            updated_at: now,
            ..session
        };
        if !self
            .repo
            .rotate_session(self.db.conn(), &rotated, &hash)
            .await?
        {
            return Err(session_revoked());
        }
        let access = self.sign_access(&rotated.user_id, &rotated.id)?;
        let has = self.consents.has(&member.id).await?;
        Ok(AuthPayload {
            access_token: access.value,
            refresh_token: next,
            access_token_expires_at: access.expires_at,
            user: to_auth_user(&member),
            is_new_user: false,
            needs_consent: !has,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::{Harness, member, session_row};
    use rb_mod_auth_port::ClientMeta;

    fn meta() -> ClientMeta {
        ClientMeta {
            ip: "1.1.1.1".into(),
            user_agent: "ua".into(),
        }
    }

    fn ready(status: &str) -> Harness {
        let h = Harness::new();
        h.members.put(member("u1", "a@x.io", status));
        let s = session_row(&h, "s1", "u1", "d1", "r1");
        h.repo.sessions.lock().unwrap().push(s);
        h
    }

    fn revoked(e: rb_kernel_core::AppError) {
        assert_eq!((e.status(), e.code()), (401, "SESSION_REVOKED"));
    }

    #[tokio::test]
    async fn refresh_reuse() {
        let h = ready("ACTIVE");
        let p = h.cases.refresh_session("r1", "d1", &meta()).await.unwrap();
        assert_ne!(p.refresh_token, "r1");
        assert!(!p.is_new_user);
        assert!(p.needs_consent);
        // the old token again is a reuse: the session is revoked, the new token too
        revoked(
            h.cases
                .refresh_session("r1", "d1", &meta())
                .await
                .unwrap_err(),
        );
        assert!(h.repo.sessions.lock().unwrap()[0].revoked_at.is_some());
        revoked(
            h.cases
                .refresh_session(&p.refresh_token, "d1", &meta())
                .await
                .unwrap_err(),
        );
    }

    #[tokio::test]
    async fn refresh_refusals() {
        let h = ready("ACTIVE");
        revoked(
            h.cases
                .refresh_session("unknown", "d1", &meta())
                .await
                .unwrap_err(),
        );
        revoked(
            h.cases
                .refresh_session("r1", "other-device", &meta())
                .await
                .unwrap_err(),
        );
        // expired
        h.clock.advance(std::time::Duration::from_secs(2 * 86400));
        revoked(
            h.cases
                .refresh_session("r1", "d1", &meta())
                .await
                .unwrap_err(),
        );
        // revoked
        let h = ready("ACTIVE");
        h.repo.sessions.lock().unwrap()[0].revoked_at = Some(h.clock.0.lock().unwrap().to_owned());
        revoked(
            h.cases
                .refresh_session("r1", "d1", &meta())
                .await
                .unwrap_err(),
        );
        // a banned member
        let h = ready("BANNED");
        let e = h
            .cases
            .refresh_session("r1", "d1", &meta())
            .await
            .unwrap_err();
        assert_eq!(e.code(), "ACCOUNT_BANNED");
        // a session whose member is gone
        let h = Harness::new();
        let s = session_row(&h, "s1", "u1", "d1", "r1");
        h.repo.sessions.lock().unwrap().push(s);
        revoked(
            h.cases
                .refresh_session("r1", "d1", &meta())
                .await
                .unwrap_err(),
        );
    }
}
