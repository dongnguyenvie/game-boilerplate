//! Test helpers: a queue that records enqueues and can be told to fail.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Mutex;

use rb_infra_queue::{BoxFuture, EnqueueOptions, Queue, QueueError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ok,
    Closed,
    /// Fails jobs whose name contains the text.
    FailOn(&'static str),
}

pub struct RecQueue {
    pub mode: Mutex<Mode>,
    pub jobs: Mutex<Vec<(String, serde_json::Value, Option<String>)>>,
    /// Slows every enqueue (keeps a relay transaction open).
    pub delay: std::time::Duration,
}

impl RecQueue {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode: Mutex::new(mode),
            jobs: Mutex::default(),
            delay: std::time::Duration::ZERO,
        }
    }

    pub fn slow(mut self, delay: std::time::Duration) -> Self {
        self.delay = delay;
        self
    }

    pub fn set(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    pub fn names(&self) -> Vec<String> {
        self.jobs
            .lock()
            .unwrap()
            .iter()
            .map(|j| j.0.clone())
            .collect()
    }

    pub fn ids(&self) -> Vec<String> {
        self.jobs
            .lock()
            .unwrap()
            .iter()
            .filter_map(|j| j.2.clone())
            .collect()
    }
}

impl Queue for RecQueue {
    fn enqueue<'a>(
        &'a self,
        name: &'a str,
        payload: serde_json::Value,
        opts: EnqueueOptions,
    ) -> BoxFuture<'a, Result<String, QueueError>> {
        let mode = *self.mode.lock().unwrap();
        let delay = self.delay;
        let res = match mode {
            Mode::Closed => Err(QueueError::Closed),
            Mode::FailOn(t) if name.contains(t) => Err(QueueError::Backend("down".into())),
            _ => {
                let id = opts.dedupe_id.clone().unwrap_or_default();
                self.jobs
                    .lock()
                    .unwrap()
                    .push((name.to_owned(), payload, opts.dedupe_id));
                Ok(id)
            }
        };
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            res
        })
    }

    fn cancel<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}
