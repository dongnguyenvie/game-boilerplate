//! Open modes (`docs/specs/open-room.md`): a request is matched at once to a free slot of the
//! oldest live room of (mode, region), or of a new room when every one is full. The node
//! publishes the human-held seats of each room; a slot is claimed with the cache's atomic `incr`,
//! so two requests (on any API instance) never get the same slot.

use std::time::Duration;

use chrono::TimeDelta;
use rb_game_ticket::directory::MatchSpecDto;
use rb_kernel_core::AppError;
use uuid::Uuid;

use super::{MatchTicket, MatchedSlot, NewMatch, OpenMatch, UseCases};
use crate::domain::{MatchmakingError, Mode, mode};

/// A room the node has not published (yet) is taken as gone after this long.
const UNSEEN_GONE_S: i64 = 20;
/// Rounds of "every room full, another request is making a new one".
const TRIES: u32 = 30;
const RETRY_EVERY: Duration = Duration::from_millis(100);

impl UseCases {
    /// Matches request `id` of `user` to a free slot of an open room of `m` and mints its ticket.
    pub(crate) async fn join_open(
        &self,
        id: Uuid,
        user: Uuid,
        m: &Mode,
        region: &str,
    ) -> Result<MatchTicket, AppError> {
        for _ in 0..TRIES {
            if let Some((om, slot)) = self.free_slot(m, region).await? {
                let mut tx = self.db.begin().await?;
                self.store
                    .insert_matched(&mut tx, id, user, m.name, region, om.id, slot)
                    .await?;
                tx.commit().await?;
                tracing::info!(match_id = %om.id, slot, mode = m.name, region, "open room slot");
                return Ok(self.ticket_for(user, &live(&om, slot)));
            }
            if self.open.create_lock(m.name, region).await? {
                let made = self.new_room(id, user, m, region).await;
                if let Err(e) = self.open.release_create_lock(m.name, region).await {
                    tracing::warn!(error = %e, "open room create lock not released");
                }
                return made;
            }
            tokio::time::sleep(RETRY_EVERY).await;
        }
        Err(MatchmakingError::NoRoom.into())
    }

    /// The first slot no human holds and nobody claimed, oldest room first; claimed.
    async fn free_slot(&self, m: &Mode, region: &str) -> Result<Option<(OpenMatch, u8)>, AppError> {
        let now = self.clock.now();
        for om in self
            .store
            .open_matches(self.db.conn(), m.name, region)
            .await?
        {
            let seats = match self.open.room(om.id).await? {
                Some(r) if r.ended => None,
                Some(r) => Some(r.seats),
                None if now - om.created_at > TimeDelta::seconds(UNSEEN_GONE_S) => None,
                // Not on the node yet: nobody is in.
                None => Some(0),
            };
            let Some(seats) = seats else {
                self.store.end_match(self.db.conn(), om.id).await?;
                tracing::info!(match_id = %om.id, mode = m.name, region, "open room gone");
                continue;
            };
            for slot in 0..m.size {
                if seats & (1 << slot) == 0 && self.open.claim(om.id, slot).await? {
                    return Ok(Some((om, slot)));
                }
            }
        }
        Ok(None)
    }

    /// A new room with every slot a bot; the request gets slot 0.
    async fn new_room(
        &self,
        id: Uuid,
        user: Uuid,
        m: &Mode,
        region: &str,
    ) -> Result<MatchTicket, AppError> {
        let Some(server) = self.picker.pick(region).await? else {
            tracing::warn!(mode = m.name, region, "no game server for an open room");
            return Err(MatchmakingError::NoRoom.into());
        };
        let match_id = Uuid::now_v7();
        let seed: u64 = rand::random();
        let now = self.clock.now();
        self.specs
            .write(&MatchSpecDto {
                match_id: match_id.hyphenated().to_string(),
                mode: m.id,
                seed,
                server_id: server.server_id.clone(),
                roster: Vec::new(),
                bots: m.bot_mask(0),
                created_unix_ms: now.timestamp_millis().max(0) as u64,
            })
            .await?;
        // A fresh match: the claim is ours.
        self.open.claim(match_id, 0).await?;
        let mut tx = self.db.begin().await?;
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
        self.store
            .insert_matched(&mut tx, id, user, m.name, region, match_id, 0)
            .await?;
        tx.commit().await?;
        tracing::info!(%match_id, mode = m.name, region, server = %server.server_id, "open room made");
        let om = OpenMatch {
            id: match_id,
            server_id: server.server_id,
            server_url: server.public_url,
            created_at: now,
        };
        Ok(self.ticket_for(user, &live(&om, 0)))
    }

    /// Rejoin of an open match: the member's newest slot that nobody got after them (the web
    /// client keeps its slot). `None` when the match is not of an open mode.
    pub(crate) async fn rejoin_open(
        &self,
        user: Uuid,
        match_id: Uuid,
    ) -> Result<Option<MatchTicket>, AppError> {
        let slots = self.store.slots_in(self.db.conn(), match_id, user).await?;
        let open = slots
            .first()
            .is_some_and(|s| mode(&s.mode, self.production).is_some_and(|m| m.open));
        if !open {
            return Ok(None);
        }
        let Some(s) = slots
            .into_iter()
            .find(|s| s.newest && s.slot.match_status == "live")
        else {
            return Err(MatchmakingError::MatchNotLive.into());
        };
        if self.open.room(match_id).await?.is_some_and(|r| r.ended) {
            return Err(MatchmakingError::MatchNotLive.into());
        }
        // Keeps the slot from another request while the new ticket can connect (a claim that is
        // still held is this member's own, or one whose request lost the race to theirs).
        self.open.claim(match_id, s.slot.slot).await?;
        Ok(Some(self.ticket_for(user, &s.slot)))
    }
}

fn live(om: &OpenMatch, slot: u8) -> MatchedSlot {
    MatchedSlot {
        match_id: om.id,
        slot,
        server_id: om.server_id.clone(),
        server_url: om.server_url.clone(),
        match_status: "live".to_owned(),
    }
}
