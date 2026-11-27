//! The matcher (§5.9): one transaction per (mode, region); also the body of the cron job.

use std::time::Instant;

use chrono::TimeDelta;
use rb_game_ticket::directory::{MatchSpecDto, RosterSlotDto};
use rb_infra_queue::{JobError, JobResult};
use rb_kernel_core::AppError;
use uuid::Uuid;

use super::{NewMatch, UseCases};
use crate::domain::{MODES, Mode, QUEUE_EXPIRY_S, mode};

impl UseCases {
    /// Forms at most one match of `m` in `region`. True when one formed.
    pub async fn form_matches(&self, m: &Mode, region: &str) -> Result<bool, AppError> {
        let started = Instant::now();
        let mut tx = self.db.begin().await?;
        let queued = self
            .store
            .lock_queue(&mut tx, m.name, region, m.size)
            .await?;
        let n = queued.len();
        let now = self.clock.now();
        let waited = queued
            .first()
            .map(|q| (now - q.created_at).to_std().unwrap_or_default())
            .unwrap_or_default();
        let ready = n == usize::from(m.size)
            || (n >= usize::from(m.min_players) && waited >= m.fill_wait(self.fill_wait));
        if !ready {
            tx.rollback().await?;
            return Ok(false);
        }
        let picking = Instant::now();
        let Some(server) = self.picker.pick(region).await? else {
            tracing::warn!(mode = m.name, region, "no game server for a ready match");
            tx.rollback().await?;
            return Ok(false);
        };
        let match_id = Uuid::now_v7();
        let seed: u64 = rand::random();
        let spec = MatchSpecDto {
            match_id: match_id.hyphenated().to_string(),
            mode: m.id,
            seed,
            server_id: server.server_id.clone(),
            roster: queued
                .iter()
                .enumerate()
                .map(|(i, q)| RosterSlotDto {
                    slot: i as u8,
                    user_id: q.user_id.hyphenated().to_string(),
                })
                .collect(),
            bots: m.bot_mask(n),
            created_unix_ms: now.timestamp_millis().max(0) as u64,
        };
        let pick_us = picking.elapsed().as_micros() as u64;
        // Before commit: an orphan spec (failed commit) just expires.
        let writing = Instant::now();
        self.specs.write(&spec).await?;
        let spec_us = writing.elapsed().as_micros() as u64;
        self.store
            .insert_match(
                &mut tx,
                &NewMatch {
                    id: match_id,
                    mode: m.name,
                    region,
                    server_id: &server.server_id,
                    server_url: &server.public_url,
                    seed,
                },
            )
            .await?;
        let ids: Vec<Uuid> = queued.iter().map(|q| q.id).collect();
        self.store.mark_matched(&mut tx, match_id, &ids).await?;
        tx.commit().await?;
        // No receiver (nobody holds a status request) is fine.
        let _ = self.settled.send(ids.into());
        // The timings of the wait for a ticket: the oldest request's time in the queue, the game
        // server pick and the spec write (both in the shared cache), and the whole pass.
        tracing::info!(
            %match_id,
            mode = m.name,
            region,
            players = n,
            bots = m.bot_mask(n).count_ones(),
            server = %server.server_id,
            waited_ms = waited.as_millis() as u64,
            pick_us,
            spec_us,
            form_us = started.elapsed().as_micros() as u64,
            "match formed"
        );
        Ok(true)
    }

    /// The cron job: every queue with requests, then the expiry.
    pub async fn run_form_matches(&self) -> JobResult {
        let retry = |e: AppError| JobError::retry(e.to_string());
        let queues = self
            .store
            .queues(self.db.conn())
            .await
            .map_err(|e| retry(e.into()))?;
        for (name, region) in queues {
            // A mode this build no longer serves stays until it expires.
            let Some(m) =
                mode(&name, self.production).or_else(|| MODES.iter().find(|m| m.name == name))
            else {
                continue;
            };
            // A queue keeps forming while it has enough players.
            while self.form_matches(m, &region).await.map_err(retry)? {}
        }
        let before = self.clock.now() - TimeDelta::seconds(QUEUE_EXPIRY_S);
        let expired = self
            .store
            .expire(self.db.conn(), before)
            .await
            .map_err(|e| retry(e.into()))?;
        if expired > 0 {
            tracing::info!(count = expired, "matchmaking requests expired");
        }
        Ok(())
    }
}
