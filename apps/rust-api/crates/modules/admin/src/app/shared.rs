//! What the sign-in steps share.

use std::time::Duration;

use chrono::{DateTime, Utc};
use rb_infra_audit::AuditEvent;
use rb_infra_ratelimit::Rule;
use rb_infra_security::{AUDIENCE_ADMIN, Claims, HashError};
use rb_kernel_core::{AppError, ids};
use serde_json::{Value, json};

use super::UseCases;
use crate::domain::{
    ACCESS_TTL, ACTION_LOCKED, ACTION_SIGN_IN, ACTION_SIGN_IN_FAILED, Account, CHALLENGE_AUDIENCE,
    CHALLENGE_TTL, Caller, ChallengePurpose, ENTITY_ADMIN_ACCOUNT, FAILURE_WINDOW, FailureStep,
    IssuedSession, LOCK_DURATION, MAX_FAILURES, Me, NewSession, SESSION_TTL, challenge_expired,
    hashing_busy, invalid_credentials, invalid_totp, locked, new_refresh_token, non_empty,
    refresh_hash, verify_code,
};

/// The public sign-in steps limited per client IP, one minute windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateKey {
    SignIn,
    Refresh,
    TotpSetup,
    TotpConfirm,
    VerifyTotp,
}

impl RateKey {
    fn key(self) -> &'static str {
        match self {
            Self::SignIn => "sign-in",
            Self::Refresh => "refresh",
            Self::TotpSetup => "totp-setup",
            Self::TotpConfirm => "totp-confirm",
            Self::VerifyTotp => "verify-totp",
        }
    }

    fn limit(self) -> u32 {
        match self {
            Self::Refresh => 30,
            _ => 10,
        }
    }
}

/// An audit row of an admin account, before the caller's fields are added.
pub(super) struct Audit {
    pub action: &'static str,
    pub actor_id: Option<String>,
    pub entity_id: Option<String>,
    pub after_state: Option<Value>,
}

impl UseCases {
    /// How long the caller waits before `key` may be called again from `ip`; `None` when allowed or
    /// when the limiter is down (fail open).
    pub async fn retry_after(&self, key: RateKey, ip: &str) -> Option<Duration> {
        let k = format!("rl:admin:{}:{ip}", key.key());
        let rule = Rule {
            limit: key.limit(),
            window: Duration::from_secs(60),
        };
        match self.limiter.allow(&k, rule).await {
            Ok(o) if !o.allowed => Some(o.retry_after),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "admin: rate limit skipped");
                None
            }
        }
    }

    /// Writes an admin-account audit row in its own transaction: the error is logged and returned
    /// as `INTERNAL`; sign-in steps ignore it.
    pub(super) async fn record_audit(&self, caller: &Caller, a: Audit) -> Result<(), AppError> {
        let event = AuditEvent {
            actor_id: a.actor_id.as_deref().and_then(|s| s.parse().ok()),
            action: a.action.to_owned(),
            entity_type: ENTITY_ADMIN_ACCOUNT.to_owned(),
            entity_id: a.entity_id,
            request_id: non_empty(&caller.request_id),
            after_state: a.after_state,
            actor_ip: non_empty(&caller.ip),
            user_agent: non_empty(&caller.user_agent),
            created_at: Some(self.clock.now()),
            ..AuditEvent::default()
        };
        let res: Result<(), AppError> = async {
            let mut tx = self.db.begin().await?;
            if let Err(e) = self.audit.write(&mut tx, event).await {
                let _ = tx.rollback().await;
                return Err(AppError::internal(e));
            }
            tx.commit().await?;
            Ok(())
        }
        .await;
        if let Err(e) = &res {
            tracing::error!(action = a.action, error = %e, "admin audit write failed");
        }
        res
    }

    /// Hashes a password on the bounded hashing pool.
    pub(super) async fn hash_password(&self, password: &str) -> Result<String, AppError> {
        self.hasher.hash(password).await.map_err(hash_error)
    }

    /// Verifies a password on the bounded hashing pool; a malformed hash is a mismatch. A saturated
    /// pool is 503 `TEMPORARILY_UNAVAILABLE`, never a mismatch, so it does not count as a failure.
    pub(super) async fn verify_password(
        &self,
        password: &str,
        hash: &str,
    ) -> Result<bool, AppError> {
        match self.hasher.verify(password, hash).await {
            Ok(ok) => Ok(ok),
            Err(HashError::Hasher(_)) => Ok(false),
            Err(e) => Err(hash_error(e)),
        }
    }

    /// The hash an unknown account is verified against, so every answer costs the same. Made once;
    /// a failed attempt (a saturated pool) is not cached.
    pub(super) async fn dummy_hash(&self) -> Result<String, AppError> {
        self.dummy_hash
            .get_or_try_init(|| async { self.hash_password(&new_refresh_token()).await })
            .await
            .cloned()
    }

    /// `ADMIN_LOCKED` while the account is locked.
    pub(super) fn assert_not_locked(&self, a: &Account) -> Result<(), AppError> {
        match a.locked_at(self.clock.now()) {
            Some(until) => Err(locked(until)),
            None => Ok(()),
        }
    }

    /// Counts a failed password or code; the fifth inside the window locks the account.
    /// Returns the error to answer.
    pub(super) async fn register_failure(
        &self,
        caller: &Caller,
        a: &Account,
        step: FailureStep,
    ) -> AppError {
        let now = self.clock.now();
        let n = match self
            .repo
            .count_failure(self.db.conn(), &a.id, now, now - FAILURE_WINDOW)
            .await
        {
            Ok(Some(n)) => n,
            Ok(None) => return AppError::internal("admin: account vanished while counting"),
            Err(e) => return AppError::from(e),
        };
        if n >= MAX_FAILURES {
            let until = now + LOCK_DURATION;
            if let Err(e) = self.repo.lock(self.db.conn(), &a.id, until, now).await {
                return AppError::from(e);
            }
            let _ = self
                .record_audit(
                    caller,
                    Audit {
                        action: ACTION_LOCKED,
                        actor_id: Some(a.id.clone()),
                        entity_id: Some(a.id.clone()),
                        after_state: Some(json!({ "step": step.as_str(), "failedAttempts": n })),
                    },
                )
                .await;
            tracing::warn!(admin_id = %a.id, until = %until, "admin_locked");
            return locked(until);
        }
        let _ = self
            .record_audit(
                caller,
                Audit {
                    action: ACTION_SIGN_IN_FAILED,
                    actor_id: Some(a.id.clone()),
                    entity_id: Some(a.id.clone()),
                    after_state: Some(json!({ "step": step.as_str(), "failedAttempts": n })),
                },
            )
            .await;
        match step {
            FailureStep::Password => invalid_credentials(),
            FailureStep::Totp => invalid_totp(),
        }
    }

    /// A five-minute challenge for `purpose`.
    pub(super) fn sign_challenge(
        &self,
        admin_id: &str,
        purpose: ChallengePurpose,
    ) -> Result<String, AppError> {
        let claims = Claims::new(admin_id, purpose.as_str(), CHALLENGE_AUDIENCE);
        let t = self
            .tokens
            .issue(claims, CHALLENGE_TTL)
            .map_err(AppError::internal)?;
        Ok(t.value)
    }

    /// The active account of a challenge issued for `purpose`, or `CHALLENGE_EXPIRED`.
    pub(super) async fn admin_for_challenge(
        &self,
        challenge: &str,
        purpose: ChallengePurpose,
    ) -> Result<Account, AppError> {
        let claims = match self.tokens.parse(challenge, CHALLENGE_AUDIENCE) {
            Ok(c) if c.session_id == purpose.as_str() && !c.subject.is_empty() => c,
            _ => return Err(challenge_expired()),
        };
        match self.repo.account(self.db.conn(), &claims.subject).await? {
            Some(a) if a.active() => Ok(a),
            _ => Err(challenge_expired()),
        }
    }

    /// Whether `code` matches the encrypted `secret_enc` at a step not used yet, and claims that
    /// step (replay guard).
    pub(super) async fn claim_code(
        &self,
        admin_id: &str,
        secret_enc: &str,
        code: &str,
    ) -> Result<bool, AppError> {
        let secret = self
            .cipher
            .decrypt(secret_enc)
            .map_err(AppError::internal)?;
        let Some(step) = verify_code(&secret, code, self.clock.now().timestamp()) else {
            return Ok(false);
        };
        Ok(self
            .repo
            .claim_totp_step(self.db.conn(), admin_id, step)
            .await?)
    }

    /// Opens a 12-hour session and signs the access token.
    pub(super) async fn start_session(
        &self,
        caller: &Caller,
        a: &Account,
        recovery_codes: Vec<String>,
    ) -> Result<IssuedSession, AppError> {
        let now = self.clock.now();
        let refresh = new_refresh_token();
        let s = NewSession {
            id: ids::new_string(),
            admin_id: a.id.clone(),
            refresh_token_hash: refresh_hash(&refresh),
            expires_at: now + SESSION_TTL,
            at: now,
            ip: non_empty(&caller.ip),
            user_agent: non_empty(&caller.user_agent),
        };
        let mut tx = self.db.begin().await?;
        if let Err(e) = self.repo.create_session(tx.conn(), &s).await {
            let _ = tx.rollback().await;
            return Err(e.into());
        }
        tx.commit().await?;
        let _ = self
            .record_audit(
                caller,
                Audit {
                    action: ACTION_SIGN_IN,
                    actor_id: Some(a.id.clone()),
                    entity_id: Some(a.id.clone()),
                    after_state: None,
                },
            )
            .await;
        let (access, access_exp) = self.access_token(&a.id, &s.id)?;
        Ok(IssuedSession {
            access_token: access,
            access_token_expires_at: access_exp,
            refresh_token: refresh,
            refresh_token_expires_at: s.expires_at,
            admin: Me::of(a),
            recovery_codes,
        })
    }

    /// A 15-minute staff access token for the session.
    pub(super) fn access_token(
        &self,
        admin_id: &str,
        session_id: &str,
    ) -> Result<(String, DateTime<Utc>), AppError> {
        let claims = Claims::new(admin_id, session_id, AUDIENCE_ADMIN);
        let t = self
            .tokens
            .issue(claims, ACCESS_TTL)
            .map_err(AppError::internal)?;
        Ok((t.value, t.expires_at))
    }
}

/// `Busy` is 503 with a retry hint; anything else is `INTERNAL`.
fn hash_error(e: HashError) -> AppError {
    match e {
        HashError::Busy => hashing_busy(),
        e => AppError::internal(e),
    }
}
