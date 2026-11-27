//! The OTP challenge engine: issuing a code (cooldown, the caller's
//! limits, one open challenge per subject) and checking it (attempts, single use). Challenges live
//! in the cache.

use std::future::Future;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::TimeDelta;
use rb_infra_ratelimit::Rule;
use rb_infra_security::{AesGcmCipher, equal_hex, hmac_sha256_hex, sha256_hex};
use rb_kernel_core::{AppError, ids};
use rb_mod_auth_port::OtpChallenge;
use serde::{Deserialize, Serialize};

use super::UseCases;
use crate::domain::{
    PUBLIC_RATE_WINDOW, otp_cooldown, otp_expired, otp_invalid, otp_locked, otp_rate_limited,
};

/// Digits of a code.
pub(crate) const OTP_CODE_LENGTH: usize = 6;
/// A challenge lives this long.
pub(crate) const OTP_TTL: Duration = Duration::from_secs(10 * 60);
/// Wrong codes before the challenge locks.
pub(crate) const OTP_MAX_ATTEMPTS: i64 = 5;
/// The wait between two codes for one subject.
pub(crate) const OTP_RESEND_COOLDOWN: Duration = Duration::from_secs(60);
/// Email codes per address and day.
pub(crate) const OTP_PER_EMAIL_PER_DAY: u32 = 10;
/// Email codes per client address and hour.
pub(crate) const OTP_PER_IP_PER_HOUR: u32 = 30;
/// SMS-pumping caps of phone OTP.
pub(crate) const SMS_NUMBER_DAILY_CAP: u32 = 5;
pub(crate) const SMS_IP_HOURLY_CAP: u32 = 10;
pub(crate) const SMS_IP_DAILY_CAP: u32 = 30;
pub(crate) const SMS_PREFIX_HOURLY_CAP: u32 = 60;
pub(crate) const SMS_PREFIX_DAILY_CAP: u32 = 300;
pub(crate) const SMS_COUNTRY_DAILY_CAP: u32 = 2000;
/// Hits per client address and window of a public sign-in operation.
pub(crate) const PUBLIC_RATE_LIMIT: u32 = 10;

pub(crate) const HOUR: Duration = Duration::from_secs(60 * 60);
pub(crate) const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn challenge_key(id: &str) -> String {
    format!("otp:ch:{id}")
}
fn attempts_key(id: &str) -> String {
    format!("otp:att:{id}")
}
/// The code of an email challenge, sealed by [`UseCases::otp_mail_cipher`], until its
/// `auth.otp-mail` job sends it: it lives as long as the challenge and goes with it, so a job that
/// runs after the challenge expired or was replaced finds nothing to send, and the code never sits
/// in the job store.
pub(crate) fn mail_code_key(id: &str) -> String {
    format!("otp:mail:{id}")
}
fn burn_key(id: &str) -> String {
    format!("otp:burn:{id}")
}
fn active_key(subject: &str) -> String {
    format!("otp:active:{}", sha256_hex(subject.as_bytes()))
}
pub(crate) fn cooldown_gate(subject: &str) -> String {
    format!("otp:cd:{}", sha256_hex(subject.as_bytes()))
}
pub(crate) fn cooldown_at(subject: &str) -> String {
    format!("otp:cdat:{}", sha256_hex(subject.as_bytes()))
}

/// `sha256` hex of a value, for the rate limit keys.
pub(crate) fn hashed(v: &str) -> String {
    sha256_hex(v.as_bytes())
}

/// One rate limit an OTP request consumes. `alert_at` logs `sms_spike` once when the counter
/// reaches it.
pub(crate) struct OtpLimit {
    pub key: String,
    pub rule: Rule,
    pub alert_at: u32,
    pub alert_label: String,
}

impl OtpLimit {
    pub(crate) fn new(key: String, limit: u32, window: Duration) -> Self {
        Self {
            key,
            rule: Rule { limit, window },
            alert_at: 0,
            alert_label: String::new(),
        }
    }

    pub(crate) fn alert(mut self, at: u32, label: String) -> Self {
        self.alert_at = at;
        self.alert_label = label;
        self
    }
}

/// The channel a challenge's code went to: a verify call accepts only its own kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OtpKind {
    Email,
    Phone,
}

impl OtpKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Email => "EMAIL",
            Self::Phone => "PHONE",
        }
    }

    /// An email address has an `@`, an E.164 number never does.
    fn of(subject: &str) -> Self {
        if subject.contains('@') {
            Self::Email
        } else {
            Self::Phone
        }
    }
}

/// The cached challenge as JSON (`email` holds the subject of either kind).
#[derive(Serialize, Deserialize)]
struct StoredChallenge {
    #[serde(rename = "email")]
    subject: String,
    #[serde(default)]
    kind: String,
    hash: String,
}

/// Whole seconds, rounded up.
pub(crate) fn seconds(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

fn cache_err(e: impl std::error::Error + Send + Sync + 'static) -> AppError {
    AppError::internal(e)
}

impl UseCases {
    /// Creates a challenge for a subject (email or E.164): cooldown, the caller's limits, one open
    /// challenge per subject, then `send` with the challenge id and the code.
    pub(crate) async fn issue_otp<F, Fut>(
        &self,
        subject: &str,
        limits: &[OtpLimit],
        send: F,
    ) -> Result<OtpChallenge, AppError>
    where
        F: FnOnce(String, String) -> Fut,
        Fut: Future<Output = Result<(), AppError>>,
    {
        let cache = &self.cache;
        let now = self.clock.now();
        if let Some(raw) = cache.get(&cooldown_at(subject)).await.map_err(cache_err)?
            && let Ok(until) = String::from_utf8_lossy(&raw).parse::<i64>()
            && until > now.timestamp()
        {
            return Err(otp_cooldown().with_extra("retryAfterSeconds", until - now.timestamp()));
        }
        for l in limits {
            self.consume_limit(l).await?;
        }
        let n = cache
            .incr(&cooldown_gate(subject), OTP_RESEND_COOLDOWN)
            .await
            .map_err(cache_err)?;
        if n != 1 {
            return Err(
                otp_cooldown().with_extra("retryAfterSeconds", seconds(OTP_RESEND_COOLDOWN))
            );
        }
        let resend_at =
            now + TimeDelta::from_std(OTP_RESEND_COOLDOWN).map_err(AppError::internal)?;
        cache
            .set(
                &cooldown_at(subject),
                resend_at.timestamp().to_string().as_bytes(),
                OTP_RESEND_COOLDOWN,
            )
            .await
            .map_err(cache_err)?;

        // A new code kills every earlier open challenge for the subject.
        if let Some(prev) = cache.get(&active_key(subject)).await.map_err(cache_err)? {
            let prev = String::from_utf8_lossy(&prev).into_owned();
            cache
                .delete(&[
                    challenge_key(&prev).as_str(),
                    attempts_key(&prev).as_str(),
                    mail_code_key(&prev).as_str(),
                ])
                .await
                .map_err(cache_err)?;
        }

        let id = ids::new_string();
        let code = new_code();
        let hash = self.otp_hash(&id, &code)?;
        let raw = serde_json::to_vec(&StoredChallenge {
            subject: subject.to_owned(),
            kind: OtpKind::of(subject).as_str().to_owned(),
            hash,
        })
        .map_err(AppError::internal)?;
        cache
            .set(&challenge_key(&id), &raw, OTP_TTL)
            .await
            .map_err(cache_err)?;
        cache
            .set(&active_key(subject), id.as_bytes(), OTP_TTL)
            .await
            .map_err(cache_err)?;
        send(id.clone(), code).await?;
        Ok(OtpChallenge {
            challenge_id: id,
            resend_available_at: resend_at,
        })
    }

    /// The subject of an open challenge, `None` once it expired, was burnt or was replaced.
    pub(crate) async fn open_challenge_subject(
        &self,
        id: &str,
    ) -> Result<Option<String>, AppError> {
        let Some(raw) = self
            .cache
            .get(&challenge_key(id))
            .await
            .map_err(cache_err)?
        else {
            return Ok(None);
        };
        let stored: StoredChallenge = serde_json::from_slice(&raw).map_err(AppError::internal)?;
        Ok(Some(stored.subject))
    }

    /// Checks the code of a challenge of `kind` and burns it; a challenge of the other
    /// kind, or one stored without a kind, answers `OTP_EXPIRED`. Returns the verified subject.
    pub(crate) async fn verify_otp(
        &self,
        kind: OtpKind,
        challenge_id: &str,
        code: &str,
    ) -> Result<String, AppError> {
        let cache = &self.cache;
        let Some(raw) = cache
            .get(&challenge_key(challenge_id))
            .await
            .map_err(cache_err)?
        else {
            return Err(otp_expired());
        };
        let stored: StoredChallenge = serde_json::from_slice(&raw).map_err(AppError::internal)?;
        if stored.kind != kind.as_str() {
            return Err(otp_expired());
        }
        let attempts = cache
            .incr(&attempts_key(challenge_id), OTP_TTL)
            .await
            .map_err(cache_err)?;
        if attempts > OTP_MAX_ATTEMPTS {
            return Err(otp_locked());
        }
        let actual = self.otp_hash(challenge_id, code.trim())?;
        if !equal_hex(&stored.hash, &actual) {
            if attempts >= OTP_MAX_ATTEMPTS {
                cache
                    .delete(&[challenge_key(challenge_id).as_str()])
                    .await
                    .map_err(cache_err)?;
                return Err(otp_locked());
            }
            return Err(otp_invalid().with_extra("attemptsLeft", OTP_MAX_ATTEMPTS - attempts));
        }
        // The burn counter is 1 for exactly one caller: the code is single-use under concurrency.
        let burned = cache
            .incr(&burn_key(challenge_id), OTP_TTL)
            .await
            .map_err(cache_err)?;
        if burned != 1 {
            return Err(otp_expired());
        }
        cache
            .delete(&[
                challenge_key(challenge_id).as_str(),
                attempts_key(challenge_id).as_str(),
            ])
            .await
            .map_err(cache_err)?;
        Ok(stored.subject)
    }

    /// HMAC-SHA256(`AUTH_OTP_SECRET`, challengeId + code), hex.
    /// The cipher of a code waiting for its mail: AES-256-GCM under a key derived
    /// from `AUTH_OTP_SECRET`, so neither the cache nor the job store holds a plain code.
    pub(crate) fn otp_mail_cipher(&self) -> Result<AesGcmCipher, AppError> {
        let secret = &self.settings.otp_secret;
        if secret.is_empty() {
            return Err(AppError::internal("AUTH_OTP_SECRET is not set"));
        }
        let hex = hmac_sha256_hex(secret.as_bytes(), b"rb-auth-otp-mail-v1");
        let key: Vec<u8> = (0..hex.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
            .collect();
        AesGcmCipher::new(&B64.encode(key)).map_err(AppError::internal)
    }

    fn otp_hash(&self, challenge_id: &str, code: &str) -> Result<String, AppError> {
        let secret = &self.settings.otp_secret;
        if secret.is_empty() {
            return Err(AppError::internal("AUTH_OTP_SECRET is not set"));
        }
        Ok(hmac_sha256_hex(
            secret.as_bytes(),
            format!("{challenge_id}{code}").as_bytes(),
        ))
    }

    /// Counts one hit of `l`; a limiter error lets the request through (fail open).
    async fn consume_limit(&self, l: &OtpLimit) -> Result<(), AppError> {
        let res = match self.limiter.allow(&l.key, l.rule).await {
            Ok(res) => res,
            Err(e) => {
                tracing::warn!(error = %e, "auth: rate limit unavailable");
                return Ok(());
            }
        };
        if !res.allowed {
            let mut retry = seconds(res.retry_after);
            if retry == 0 {
                retry = seconds(l.rule.window);
            }
            return Err(otp_rate_limited().with_extra("retryAfterSeconds", retry));
        }
        if l.alert_at > 0 && l.rule.limit.saturating_sub(res.remaining) == l.alert_at {
            let label = if l.alert_label.is_empty() {
                l.key.as_str()
            } else {
                l.alert_label.as_str()
            };
            tracing::error!(
                "sms_spike {label} reached {}/{} in {}s",
                l.alert_at,
                l.rule.limit,
                seconds(l.rule.window)
            );
        }
        Ok(())
    }

    /// Counts a call of a public sign-in operation from the client address (key
    /// `rl:member.<op>:ip:<sha256>`, 10 per 10 minutes): the wait before the next allowed call when
    /// refused. A limiter error lets the call through (fail open).
    pub async fn public_retry_after(&self, operation: &str, ip: &str) -> Option<Duration> {
        let key = format!("rl:member.{operation}:ip:{}", hashed(ip));
        let rule = Rule {
            limit: PUBLIC_RATE_LIMIT,
            window: PUBLIC_RATE_WINDOW,
        };
        match self.limiter.allow(&key, rule).await {
            Ok(o) if !o.allowed => Some(o.retry_after),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "auth: public rate limit skipped");
                None
            }
        }
    }
}

/// A uniformly random code of [`OTP_CODE_LENGTH`] digits, zero padded.
fn new_code() -> String {
    let n: u32 = rand::random_range(0..1_000_000);
    format!("{n:0width$}", width = OTP_CODE_LENGTH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::Harness;
    use rb_infra_cache::Cache;
    use std::sync::{Arc, Mutex};

    async fn issue(
        h: &Harness,
        subject: &str,
        limits: &[OtpLimit],
    ) -> Result<(String, String), AppError> {
        let seen = Arc::new(Mutex::new(String::new()));
        let s2 = seen.clone();
        let ch = h
            .cases
            .issue_otp(subject, limits, |_, code| async move {
                *s2.lock().unwrap() = code;
                Ok(())
            })
            .await?;
        let code = seen.lock().unwrap().clone();
        Ok((ch.challenge_id, code))
    }

    #[tokio::test]
    async fn issue_cooldown_and_replace() {
        let h = Harness::new();
        let (first, _) = issue(&h, "a@x.io", &[]).await.unwrap();
        let err = issue(&h, "a@x.io", &[]).await.unwrap_err();
        assert_eq!(err.code(), "OTP_COOLDOWN");
        assert!(format!("{:?}", err.extra()).contains("retryAfterSeconds"));
        // the cooldown is per subject
        let (second, code) = issue(&h, "b@x.io", &[]).await.unwrap();
        assert_ne!(first, second);
        // Once the cooldown passes, a new code kills the earlier challenge
        h.cache
            .delete(&[
                cooldown_gate("a@x.io").as_str(),
                cooldown_at("a@x.io").as_str(),
            ])
            .await
            .unwrap();
        let (third, _) = issue(&h, "a@x.io", &[]).await.unwrap();
        assert_eq!(
            h.cases
                .verify_otp(OtpKind::Email, &first, "000000")
                .await
                .unwrap_err()
                .code(),
            "OTP_EXPIRED"
        );
        assert!(!third.is_empty());
        assert!(
            h.cases
                .verify_otp(OtpKind::Email, &second, &code)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn verify_attempts_lock_burn_and_kind() {
        let h = Harness::new();
        let (id, code) = issue(&h, "a@x.io", &[]).await.unwrap();
        let wrong = if code == "000000" { "000001" } else { "000000" };
        // another kind is expired and does not count an attempt
        assert_eq!(
            h.cases
                .verify_otp(OtpKind::Phone, &id, &code)
                .await
                .unwrap_err()
                .code(),
            "OTP_EXPIRED"
        );
        for left in [4, 3, 2, 1] {
            let e = h
                .cases
                .verify_otp(OtpKind::Email, &id, wrong)
                .await
                .unwrap_err();
            assert_eq!(e.code(), "OTP_INVALID");
            assert!(format!("{:?}", e.extra()).contains(&left.to_string()));
        }
        assert_eq!(
            h.cases
                .verify_otp(OtpKind::Email, &id, wrong)
                .await
                .unwrap_err()
                .code(),
            "OTP_LOCKED"
        );
        // locked: even the right code is refused now (challenge gone)
        assert!(
            h.cases
                .verify_otp(OtpKind::Email, &id, &code)
                .await
                .is_err()
        );

        // single use
        h.cache
            .delete(&[
                cooldown_gate("a@x.io").as_str(),
                cooldown_at("a@x.io").as_str(),
            ])
            .await
            .unwrap();
        let (id, code) = issue(&h, "a@x.io", &[]).await.unwrap();
        assert_eq!(
            h.cases
                .verify_otp(OtpKind::Email, &id, &format!(" {code} "))
                .await
                .unwrap(),
            "a@x.io"
        );
        assert_eq!(
            h.cases
                .verify_otp(OtpKind::Email, &id, &code)
                .await
                .unwrap_err()
                .code(),
            "OTP_EXPIRED"
        );
    }

    #[tokio::test]
    async fn hash_is_go_hmac() {
        let h = Harness::new();
        let (id, code) = issue(&h, "a@x.io", &[]).await.unwrap();
        // hex(HMAC-SHA256(secret, challengeId+code)); the stored hash is that value
        let want = hmac_sha256_hex(b"secret", format!("{id}{code}").as_bytes());
        let raw = h.cache.get(&challenge_key(&id)).await.unwrap().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["hash"], want);
        assert_eq!(v["kind"], "EMAIL");
        assert_eq!(v["email"], "a@x.io");
        // a challenge in the stored JSON shape (kind PHONE) verifies
        let go_id = "01GOCHALLENGE";
        let go = serde_json::json!({"email":"+84900000001","kind":"PHONE","hash":hmac_sha256_hex(b"secret", format!("{go_id}123456").as_bytes())});
        h.cache
            .set(&challenge_key(go_id), go.to_string().as_bytes(), OTP_TTL)
            .await
            .unwrap();
        assert_eq!(
            h.cases
                .verify_otp(OtpKind::Phone, go_id, "123456")
                .await
                .unwrap(),
            "+84900000001"
        );
    }

    #[tokio::test]
    async fn limits_rate_limited() {
        let h = Harness::new();
        let lim = || vec![OtpLimit::new("k:t".into(), 2, HOUR)];
        for i in 0..2 {
            issue(&h, &format!("u{i}@x.io"), &lim()).await.unwrap();
        }
        let e = issue(&h, "u9@x.io", &lim()).await.unwrap_err();
        assert_eq!(e.code(), "RATE_LIMITED");
        assert!(format!("{:?}", e.extra()).contains("retryAfterSeconds"));
        assert_eq!(seconds(Duration::from_millis(1500)), 2);
    }
}
