//! `JobRegistry`: the handlers and schedules modules register in `jobs(&mut JobRegistry)`.

use std::collections::BTreeMap;
use std::future::Future;
use std::str::FromStr;
use std::sync::Arc;

use apalis_cron::Schedule;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::job::{HandlerOptions, Job, JobResult, validate_name};
use crate::{BoxFuture, QueueError};

pub(crate) type HandlerFn = Arc<dyn Fn(Job) -> BoxFuture<'static, JobResult> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Registered {
    pub handler: HandlerFn,
    pub opts: HandlerOptions,
}

/// A cron schedule: on each tick (UTC) it enqueues `job` with `payload`.
#[derive(Clone)]
pub(crate) struct ScheduleEntry {
    pub id: String,
    pub spec: String,
    pub cron: Schedule,
    pub job: String,
    pub payload: serde_json::Value,
}

/// The job table of one process: one handler per exact job name, plus the schedules.
#[derive(Clone, Default)]
pub struct JobRegistry {
    pub(crate) handlers: BTreeMap<String, Registered>,
    pub(crate) schedules: Vec<ScheduleEntry>,
    declared: Vec<String>,
}

impl std::fmt::Debug for JobRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobRegistry")
            .field("handlers", &self.handlers.keys().collect::<Vec<_>>())
            .field(
                "schedules",
                &self.schedules.iter().map(|s| &s.id).collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl JobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds `handler` to the exact job `name` with the default [`HandlerOptions`].
    pub fn register<F, Fut>(&mut self, name: &str, handler: F) -> Result<&mut Self, QueueError>
    where
        F: Fn(Job) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = JobResult> + Send + 'static,
    {
        self.register_with(name, HandlerOptions::default(), handler)
    }

    /// Binds `handler` to `name` with `opts`; a second handler for one name is refused.
    pub fn register_with<F, Fut>(
        &mut self,
        name: &str,
        opts: HandlerOptions,
        handler: F,
    ) -> Result<&mut Self, QueueError>
    where
        F: Fn(Job) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = JobResult> + Send + 'static,
    {
        validate_name(name)?;
        if self.handlers.contains_key(name) {
            return Err(QueueError::DuplicateHandler(name.to_owned()));
        }
        let handler: HandlerFn = Arc::new(move |job| Box::pin(handler(job)));
        self.handlers
            .insert(name.to_owned(), Registered { handler, opts });
        Ok(self)
    }

    /// Like [`Self::register_with`] with the payload decoded into `T`; a payload that does not
    /// decode fails the job permanently.
    pub fn register_typed<T, F, Fut>(
        &mut self,
        name: &str,
        opts: HandlerOptions,
        handler: F,
    ) -> Result<&mut Self, QueueError>
    where
        T: DeserializeOwned + Send + 'static,
        F: Fn(T, Job) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = JobResult> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.register_with(name, opts, move |job: Job| {
            let handler = Arc::clone(&handler);
            async move {
                let payload = job.payload::<T>()?;
                handler(payload, job).await
            }
        })
    }

    /// Declares a job name this process enqueues and must handle; [`Self::check`] fails boot when
    /// it has no handler.
    pub fn declare(&mut self, name: &str) -> &mut Self {
        self.declared.push(name.to_owned());
        self
    }

    /// Adds a cron schedule. `id` names it and dedupes its ticks across processes;
    /// `spec` is a 5-field cron (`min hour dom month dow`) in UTC, or 6 fields with seconds first;
    /// each tick enqueues `job` with `payload`.
    pub fn schedule<P: Serialize>(
        &mut self,
        id: &str,
        spec: &str,
        job: &str,
        payload: &P,
    ) -> Result<&mut Self, QueueError> {
        validate_name(job)?;
        if id.is_empty() || self.schedules.iter().any(|s| s.id == id) {
            return Err(QueueError::InvalidSchedule {
                id: id.to_owned(),
                reason: "duplicate or empty id".into(),
            });
        }
        let cron = parse_cron(spec).map_err(|reason| QueueError::InvalidSchedule {
            id: id.to_owned(),
            reason,
        })?;
        let payload =
            serde_json::to_value(payload).map_err(|e| QueueError::Payload(e.to_string()))?;
        self.schedules.push(ScheduleEntry {
            id: id.to_owned(),
            spec: spec.to_owned(),
            cron,
            job: job.to_owned(),
            payload,
        });
        Ok(self)
    }

    /// Merges the registrations of `other` (one registry per module, merged by `rb_app`).
    pub fn merge(&mut self, other: JobRegistry) -> Result<&mut Self, QueueError> {
        for (name, reg) in other.handlers {
            if self.handlers.contains_key(&name) {
                return Err(QueueError::DuplicateHandler(name));
            }
            self.handlers.insert(name, reg);
        }
        for s in other.schedules {
            if self.schedules.iter().any(|x| x.id == s.id) {
                return Err(QueueError::InvalidSchedule {
                    id: s.id,
                    reason: "duplicate id".into(),
                });
            }
            self.schedules.push(s);
        }
        self.declared.extend(other.declared);
        Ok(self)
    }

    /// Boot check: every declared name and every schedule's job has a handler.
    pub fn check(&self) -> Result<(), QueueError> {
        let missing = self
            .declared
            .iter()
            .chain(self.schedules.iter().map(|s| &s.job))
            .find(|n| !self.handlers.contains_key(*n));
        match missing {
            Some(name) => Err(QueueError::MissingHandler(name.clone())),
            None => Ok(()),
        }
    }

    /// The registered job names (sorted).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.handlers.keys().map(String::as_str)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Registered> {
        self.handlers.get(name)
    }
}

/// Parses a 5-field spec (seconds = 0 prepended) or a 6/7-field one.
fn parse_cron(spec: &str) -> Result<Schedule, String> {
    let fields = spec.split_whitespace().count();
    let full = if fields == 5 {
        format!("0 {spec}")
    } else {
        spec.to_owned()
    };
    Schedule::from_str(&full).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::job::JobError;

    async fn ok(_: Job) -> JobResult {
        Ok(())
    }

    #[test]
    fn register_refuses_duplicate_and_invalid() {
        let mut r = JobRegistry::new();
        r.register("users.send-otp", ok).unwrap();
        r.register("users.purge", ok).unwrap();
        assert!(matches!(
            r.register("users.send-otp", ok),
            Err(QueueError::DuplicateHandler(n)) if n == "users.send-otp"
        ));
        assert!(matches!(
            r.register_with("Users.x", HandlerOptions::default(), ok),
            Err(QueueError::InvalidName(_))
        ));
        assert!(matches!(
            r.register_typed::<u32, _, _>("nodot", HandlerOptions::default(), |_, _| ok(dummy())),
            Err(QueueError::InvalidName(_))
        ));
        assert_eq!(
            r.names().collect::<Vec<_>>(),
            ["users.purge", "users.send-otp"]
        );
        assert!(r.get("users.purge").is_some());
        assert!(r.get("users.none").is_none());
        assert!(format!("{r:?}").contains("users.purge"));

        let mut other = JobRegistry::new();
        other.register("users.purge", ok).unwrap();
        assert!(matches!(
            r.merge(other),
            Err(QueueError::DuplicateHandler(_))
        ));
        let mut other = JobRegistry::new();
        other.register("chats.close", ok).unwrap();
        r.merge(other).unwrap();
        assert_eq!(r.names().count(), 3);
    }

    fn dummy() -> Job {
        Job {
            id: "i".into(),
            name: "a.b".into(),
            payload: serde_json::Value::Null,
            attempt: 1,
            enqueued_at: chrono::Utc::now(),
        }
    }

    #[tokio::test]
    async fn typed_handler_decodes_or_fails_permanently() {
        let mut r = JobRegistry::new();
        r.register_typed::<u32, _, _>("a.typed", HandlerOptions::default(), |n, _job| async move {
            if n == 7 {
                Ok(())
            } else {
                Err(JobError::retry("not seven"))
            }
        })
        .unwrap();
        let reg = r.get("a.typed").unwrap().clone();
        let mut job = dummy();
        job.payload = serde_json::json!(7);
        assert!((reg.handler)(job.clone()).await.is_ok());
        job.payload = serde_json::json!(8);
        assert!(!(reg.handler)(job.clone()).await.unwrap_err().is_permanent());
        job.payload = serde_json::json!("seven");
        assert!((reg.handler)(job).await.unwrap_err().is_permanent());
    }

    #[test]
    fn schedule_parses_and_refuses() {
        let mut r = JobRegistry::new();
        r.schedule("daily", "0 8 * * *", "users.purge", &serde_json::json!({}))
            .unwrap();
        r.schedule("every-second", "* * * * * *", "users.purge", &1)
            .unwrap();
        assert_eq!(r.schedules[0].spec, "0 8 * * *");
        // 5 fields run at second 0, in UTC
        let next = r.schedules[0].cron.upcoming(chrono::Utc).next().unwrap();
        assert_eq!(chrono::Timelike::second(&next), 0);
        assert_eq!(chrono::Timelike::hour(&next), 8);
        assert!(matches!(
            r.schedule("daily", "0 9 * * *", "users.purge", &1),
            Err(QueueError::InvalidSchedule { .. })
        ));
        assert!(matches!(
            r.schedule("", "0 9 * * *", "users.purge", &1),
            Err(QueueError::InvalidSchedule { .. })
        ));
        for bad in [
            "",
            "nope",
            "61 * * * *",
            "* * * *",
            "0 25 * * *",
            "* * * * * * * *",
        ] {
            assert!(
                matches!(
                    r.schedule("bad", bad, "users.purge", &1),
                    Err(QueueError::InvalidSchedule { .. })
                ),
                "{bad:?}"
            );
        }
        assert!(matches!(
            r.schedule("x", "0 8 * * *", "BadName", &1),
            Err(QueueError::InvalidName(_))
        ));
        // a failed schedule leaves no entry behind
        assert_eq!(r.schedules.len(), 2);
        let mut other = JobRegistry::new();
        other
            .schedule("daily", "0 8 * * *", "users.purge", &1)
            .unwrap();
        assert!(matches!(
            r.merge(other),
            Err(QueueError::InvalidSchedule { .. })
        ));
    }

    #[test]
    fn check_reports_missing_handler() {
        let mut r = JobRegistry::new();
        assert!(r.check().is_ok());
        r.declare("users.send-otp");
        assert!(matches!(r.check(), Err(QueueError::MissingHandler(n)) if n == "users.send-otp"));
        r.register("users.send-otp", ok).unwrap();
        assert!(r.check().is_ok());
        r.schedule("s", "0 8 * * *", "users.purge", &1).unwrap();
        assert!(matches!(r.check(), Err(QueueError::MissingHandler(n)) if n == "users.purge"));
        r.register("users.purge", ok).unwrap();
        assert!(r.check().is_ok());
        // merged declarations are kept
        let mut other = JobRegistry::new();
        other.declare("chats.close");
        r.merge(other).unwrap();
        assert!(matches!(r.check(), Err(QueueError::MissingHandler(n)) if n == "chats.close"));
        // start refuses it too
        let q = crate::QueueService::memory();
        assert!(matches!(
            q.start(r, crate::WorkerConfig::default()),
            Err(QueueError::MissingHandler(_))
        ));
    }
}
