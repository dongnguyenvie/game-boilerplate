//! Memory driver: one process, jobs in a channel, delays on tokio timers. For tests and
//! single-process dev; waiting jobs are lost with the process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Utc};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinSet;

use crate::backend::{Backend, Dedupe, Dispatcher};
use crate::job::Envelope;
use crate::{BoxFuture, QueueError, WorkerConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Waiting,
    Running,
}

pub(crate) struct MemoryBackend {
    states: Arc<Mutex<HashMap<String, State>>>,
    tx: mpsc::UnboundedSender<Envelope>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<Envelope>>>,
}

impl MemoryBackend {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            states: Arc::default(),
            tx,
            rx: Mutex::new(Some(rx)),
        }
    }

    fn with_states<R>(&self, f: impl FnOnce(&mut HashMap<String, State>) -> R) -> R {
        f(&mut self.states.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Backend for MemoryBackend {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn push(
        &self,
        env: Envelope,
        run_at: Option<DateTime<Utc>>,
        dedupe: Dedupe,
    ) -> BoxFuture<'_, Result<String, QueueError>> {
        Box::pin(async move {
            let id = env.id.clone();
            let fresh = self.with_states(|s| {
                if dedupe != Dedupe::None && s.contains_key(&id) {
                    return false;
                }
                s.insert(id.clone(), State::Waiting);
                true
            });
            if !fresh {
                return Ok(id);
            }
            let wait = run_at.and_then(|at| (at - Utc::now()).to_std().ok());
            match wait {
                Some(wait) if !wait.is_zero() => {
                    let tx = self.tx.clone();
                    // Queue-internal timer, not request work.
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = tx.send(env);
                    });
                }
                _ => self.tx.send(env).map_err(|_| QueueError::Closed)?,
            }
            Ok(id)
        })
    }

    fn cancel<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async move {
            self.with_states(|s| {
                if s.get(id) == Some(&State::Waiting) {
                    s.remove(id);
                }
            });
            Ok(())
        })
    }

    fn claim_tick<'a>(
        &'a self,
        _schedule_id: &'a str,
        _tick: i64,
    ) -> BoxFuture<'a, Result<bool, QueueError>> {
        // One process: every tick is ours.
        Box::pin(std::future::ready(Ok(true)))
    }

    fn begin<'a>(&'a self, env: &'a Envelope) -> BoxFuture<'a, Result<bool, QueueError>> {
        Box::pin(async move {
            Ok(self.with_states(|s| match s.get_mut(&env.id) {
                Some(state) => {
                    *state = State::Running;
                    true
                }
                None => false,
            }))
        })
    }

    fn release<'a>(&'a self, env: &'a Envelope) -> BoxFuture<'a, Result<(), QueueError>> {
        Box::pin(async move {
            self.with_states(|s| {
                // A retry already queued under this id keeps it.
                if s.get(&env.id) == Some(&State::Running) {
                    s.remove(&env.id);
                }
            });
            Ok(())
        })
    }

    fn run(
        &self,
        dispatcher: Arc<Dispatcher>,
        cfg: WorkerConfig,
        mut stop: watch::Receiver<bool>,
    ) -> Result<BoxFuture<'static, Result<(), QueueError>>, QueueError> {
        let mut rx = self
            .rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or(QueueError::AlreadyStarted)?;
        Ok(Box::pin(async move {
            let permits = Arc::new(Semaphore::new(cfg.concurrency.max(1)));
            let mut running = JoinSet::new();
            loop {
                let permit = tokio::select! {
                    p = Arc::clone(&permits).acquire_owned() => p.map_err(|_| QueueError::Closed)?,
                    _ = stop.wait_for(|s| *s) => break,
                };
                let env = tokio::select! {
                    env = rx.recv() => match env { Some(env) => env, None => break },
                    _ = stop.wait_for(|s| *s) => break,
                };
                let dispatcher = Arc::clone(&dispatcher);
                running.spawn(async move {
                    dispatcher.dispatch(env).await;
                    drop(permit);
                });
                while running.try_join_next().is_some() {}
            }
            let drain = async { while running.join_next().await.is_some() {} };
            if tokio::time::timeout(cfg.shutdown_timeout, drain)
                .await
                .is_err()
            {
                tracing::warn!("queue(memory): shutdown budget spent; cancelling running jobs");
                running.abort_all();
            }
            Ok(())
        }))
    }
}
