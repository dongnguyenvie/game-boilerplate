//! `GET /v1/matchmaking/requests/{id}`: the status, and a fresh ticket once matched.
//!
//! With a wait, a queued request is held (long poll) and answered as soon as it leaves the queue.
//! The held request also forms its queue when the fill wait is over, so a match does not wait for
//! the cron job's tick and the queue driver's poll interval behind it (docs/decisions.md).

use std::sync::Arc;
use std::time::Duration;

use rb_kernel_core::AppError;
use tokio::sync::broadcast::Receiver;
use tokio::time::Instant;
use uuid::Uuid;

use super::{MatchTicket, RequestView, UseCases, uuid_of};
use crate::domain::{MAX_POLL_WAIT, MatchmakingError, POLL_RECHECK, RequestStatus, mode};

/// Sleeps past the due time by this much, so the matcher's `waited >= fill_wait` holds.
const DUE_MARGIN: Duration = Duration::from_millis(1);

impl UseCases {
    pub async fn poll(
        &self,
        user_id: &str,
        id: &str,
        wait: Duration,
    ) -> Result<(RequestStatus, Option<MatchTicket>), AppError> {
        let user = uuid_of(user_id)?;
        let id = uuid_of(id)?;
        let deadline = Instant::now() + wait.min(MAX_POLL_WAIT);
        // Before the first read, so a match formed between a read and the sleep still wakes.
        let mut settled = self.settled.subscribe();
        loop {
            let r = self
                .store
                .get(self.db.conn(), id, user)
                .await?
                .ok_or(MatchmakingError::NotFound)?;
            let left = deadline.saturating_duration_since(Instant::now());
            if r.status != RequestStatus::Queued || left.is_zero() {
                return Ok(self.answer(user, &r));
            }
            if let Some(nap) = self.form_when_due(&r).await {
                sleep_unless_settled(&mut settled, id, nap.min(left)).await;
            }
        }
    }

    fn answer(&self, user: Uuid, r: &RequestView) -> (RequestStatus, Option<MatchTicket>) {
        let ticket = match (&r.status, &r.matched) {
            (RequestStatus::Matched, Some(m)) if m.match_status == "live" => {
                Some(self.ticket_for(user, m))
            }
            _ => None,
        };
        (r.status, ticket)
    }

    /// Forms the queue of `r` once its fill wait is over. `None`: a match formed, read again
    /// now; otherwise how long to sleep before that.
    async fn form_when_due(&self, r: &RequestView) -> Option<Duration> {
        let Some(m) = mode(&r.mode, self.production) else {
            return Some(POLL_RECHECK);
        };
        let waited = (self.clock.now() - r.created_at)
            .to_std()
            .unwrap_or_default();
        let until_due = m.fill_wait(self.fill_wait).saturating_sub(waited);
        if !until_due.is_zero() {
            return Some((until_due + DUE_MARGIN).min(POLL_RECHECK));
        }
        match self.form_matches(m, &r.region).await {
            Ok(true) => None,
            Ok(false) => Some(POLL_RECHECK),
            Err(e) => {
                tracing::warn!(error = %e, mode = m.name, region = %r.region, "match forming failed");
                Some(POLL_RECHECK)
            }
        }
    }
}

/// Sleeps for `nap`, or until request `id` leaves the queue in this process.
async fn sleep_unless_settled(settled: &mut Receiver<Arc<[Uuid]>>, id: Uuid, nap: Duration) {
    let sleep = tokio::time::sleep(nap);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            () = &mut sleep => return,
            batch = settled.recv() => match batch {
                Ok(ids) if !ids.contains(&id) => {}
                // This request, or batches missed (lagged): read it again.
                _ => return,
            },
        }
    }
}
