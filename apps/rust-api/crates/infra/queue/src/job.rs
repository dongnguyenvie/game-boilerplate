//! The job vocabulary modules see: names, payloads, handler results and options.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One run of a handler.
#[derive(Debug, Clone)]
pub struct Job {
    /// The job id: the dedupe id when the enqueue gave one, else a UUID v7.
    pub id: String,
    /// `<lane>.<job-kebab>`.
    pub name: String,
    /// The JSON payload (ids, not entities).
    pub payload: serde_json::Value,
    /// 1 on the first run.
    pub attempt: u32,
    pub enqueued_at: DateTime<Utc>,
}

impl Job {
    /// Decodes the payload; a payload that does not match is [`JobError::Permanent`] (a retry
    /// would fail the same way).
    pub fn payload<T: serde::de::DeserializeOwned>(&self) -> Result<T, JobError> {
        serde_json::from_value(self.payload.clone())
            .map_err(|e| JobError::permanent(format!("{}: invalid payload: {e}", self.name)))
    }
}

/// A failed run: [`JobError::Retry`] runs the job again after the backoff until its attempts are
/// spent; [`JobError::Permanent`] never retries. Either way the last failure is logged at ERROR
/// (the dead letter).
#[derive(Debug, Clone, thiserror::Error)]
pub enum JobError {
    #[error("{0}")]
    Retry(String),
    #[error("permanent: {0}")]
    Permanent(String),
}

impl JobError {
    pub fn retry(msg: impl Into<String>) -> Self {
        Self::Retry(msg.into())
    }
    pub fn permanent(msg: impl Into<String>) -> Self {
        Self::Permanent(msg.into())
    }
    pub fn is_permanent(&self) -> bool {
        matches!(self, Self::Permanent(_))
    }
}

/// What a handler returns.
pub type JobResult = Result<(), JobError>;

/// Retries and the deadline of one job name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandlerOptions {
    /// Attempts in all, at least 1.
    pub max_attempts: u32,
    /// Delay before the second attempt; doubles each time, capped at [`MAX_BACKOFF`].
    pub backoff: Duration,
    /// Bounds one attempt; an attempt past it is a retryable failure.
    pub timeout: Duration,
}

/// Caps the retry delay.
pub const MAX_BACKOFF: Duration = Duration::from_secs(3600);

impl Default for HandlerOptions {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            backoff: Duration::from_secs(5),
            timeout: Duration::from_secs(300),
        }
    }
}

impl HandlerOptions {
    pub fn attempts(mut self, n: u32) -> Self {
        self.max_attempts = n.max(1);
        self
    }
    pub fn backoff(mut self, d: Duration) -> Self {
        self.backoff = d;
        self
    }
    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = d;
        self
    }

    /// The backoff before attempt + 1 after `attempt` failed.
    pub fn retry_delay(&self, attempt: u32) -> Duration {
        let mut d = self.backoff;
        let mut i = 1;
        while i < attempt && d < MAX_BACKOFF {
            d = d.saturating_mul(2);
            i += 1;
        }
        d.min(MAX_BACKOFF)
    }
}

/// Options of one enqueue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnqueueOptions {
    /// Run no sooner than this from now.
    pub delay: Option<Duration>,
    /// Dedupe id `<lane>:<job>:<entity>`: while a job with this id waits, is delayed, retries or
    /// runs, another enqueue with it is a no-op that returns the id; a finished or dead one is
    /// replaced. It is also the handle for [`crate::Queue::cancel`].
    pub dedupe_id: Option<String>,
    /// Overrides the attempts of the handler's registration.
    pub max_attempts: Option<u32>,
}

impl EnqueueOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn delay(mut self, d: Duration) -> Self {
        self.delay = Some(d);
        self
    }
    pub fn dedupe_id(mut self, id: impl Into<String>) -> Self {
        self.dedupe_id = Some(id.into());
        self
    }
    pub fn max_attempts(mut self, n: u32) -> Self {
        self.max_attempts = Some(n.max(1));
        self
    }
}

/// Checks `<lane>.<job-kebab>`: a lowercase lane (letters and digits), a dot, then
/// lowercase kebab words.
pub fn validate_name(name: &str) -> Result<(), crate::QueueError> {
    let ok = name.split_once('.').is_some_and(|(lane, job)| {
        let lane_ok = !lane.is_empty()
            && lane
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && lane.starts_with(|c: char| c.is_ascii_lowercase());
        let job_ok = !job.is_empty()
            && job.split('-').all(|w| {
                !w.is_empty()
                    && w.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            });
        lane_ok && job_ok
    });
    if ok {
        Ok(())
    } else {
        Err(crate::QueueError::InvalidName(name.to_owned()))
    }
}

/// What the drivers store per job: the payload plus what retries and dedupe need. Internal; its
/// JSON is the apalis job body (`apalis.jobs.job` in Postgres).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Envelope {
    pub id: String,
    pub name: String,
    pub payload: serde_json::Value,
    /// 1 on the first run.
    pub attempt: u32,
    /// Set by the enqueue; `None` = the registration's attempts.
    #[serde(default)]
    pub max_attempts: Option<u32>,
    /// True when `id` is a dedupe id (released when the job finishes).
    #[serde(default)]
    pub deduped: bool,
    pub enqueued_at: DateTime<Utc>,
}

impl Envelope {
    pub fn job(&self) -> Job {
        Job {
            id: self.id.clone(),
            name: self.name.clone(),
            payload: self.payload.clone(),
            attempt: self.attempt,
            enqueued_at: self.enqueued_at,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn retry_delay_doubles_and_caps() {
        let o = HandlerOptions::default().backoff(Duration::from_secs(5));
        assert_eq!(o.retry_delay(0), Duration::from_secs(5));
        assert_eq!(o.retry_delay(1), Duration::from_secs(5));
        assert_eq!(o.retry_delay(2), Duration::from_secs(10));
        assert_eq!(o.retry_delay(3), Duration::from_secs(20));
        assert_eq!(o.retry_delay(4), Duration::from_secs(40));
        assert_eq!(o.retry_delay(40), MAX_BACKOFF);
        assert_eq!(o.retry_delay(u32::MAX), MAX_BACKOFF);
        let zero = HandlerOptions::default().backoff(Duration::ZERO);
        assert_eq!(zero.retry_delay(9), Duration::ZERO);
        let big = HandlerOptions::default().backoff(Duration::from_secs(7200));
        assert_eq!(
            big.retry_delay(1),
            MAX_BACKOFF,
            "even the first delay is capped"
        );
    }

    #[test]
    fn validate_name_rules() {
        for ok in [
            "users.send-otp",
            "a.b",
            "lane2.job-2-x",
            "notifications.send-digest",
        ] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "Users.x",
            "users.",
            "users.Send_otp",
            ".x",
            "x",
            "",
            "a..b",
            "users.-a",
            "users.a-",
            "users.a--b",
            "1users.x",
            "us-ers.x",
            "users.send_otp",
            "users.a.b",
            "users.sé",
        ] {
            assert!(
                matches!(validate_name(bad), Err(crate::QueueError::InvalidName(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn options_builders_and_payload_decoding() {
        assert_eq!(HandlerOptions::default().attempts(0).max_attempts, 1);
        assert_eq!(EnqueueOptions::new().max_attempts(0).max_attempts, Some(1));
        let o = EnqueueOptions::new()
            .dedupe_id("a:b:c")
            .delay(Duration::from_secs(2));
        assert_eq!(o.dedupe_id.as_deref(), Some("a:b:c"));
        assert_eq!(o.delay, Some(Duration::from_secs(2)));

        #[derive(Deserialize, Debug, PartialEq)]
        struct P {
            n: u32,
        }
        let mut job = Job {
            id: "i".into(),
            name: "a.b".into(),
            payload: serde_json::json!({ "n": 4 }),
            attempt: 1,
            enqueued_at: Utc::now(),
        };
        assert_eq!(job.payload::<P>().unwrap(), P { n: 4 });
        job.payload = serde_json::json!({ "n": "x" });
        let err = job.payload::<P>().unwrap_err();
        assert!(
            err.is_permanent(),
            "an undecodable payload never succeeds on retry"
        );
        assert!(!JobError::retry("x").is_permanent());
    }
}
