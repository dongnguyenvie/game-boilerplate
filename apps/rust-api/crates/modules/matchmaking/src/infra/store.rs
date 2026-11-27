//! sqlx: `matchmaking_requests`, `matchmaking_matches`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_db::{Conn, DbError, Tx, first};
use uuid::Uuid;

use crate::app::{
    MatchedSlot, NewMatch, NewRequest, OpenMatch, OwnedSlot, Queued, RequestStore, RequestView,
};
use crate::domain::RequestStatus;

/// Stateless: the connection comes in as a [`Conn`] or a [`Tx`].
pub struct PgStore;

#[derive(sqlx::FromRow)]
struct ViewRow {
    id: Uuid,
    status: String,
    mode: String,
    region: String,
    created_at: DateTime<Utc>,
    match_id: Option<Uuid>,
    slot: Option<i16>,
    server_id: Option<String>,
    server_url: Option<String>,
    match_status: Option<String>,
}

#[derive(sqlx::FromRow)]
struct SlotRow {
    match_id: Uuid,
    slot: i16,
    server_id: String,
    server_url: String,
    match_status: String,
}

impl From<SlotRow> for MatchedSlot {
    fn from(r: SlotRow) -> Self {
        Self {
            match_id: r.match_id,
            slot: r.slot as u8,
            server_id: r.server_id,
            server_url: r.server_url,
            match_status: r.match_status,
        }
    }
}

fn bad_status(v: &str) -> DbError {
    DbError::Other(sqlx::Error::Decode(
        format!("matchmaking_requests.status: unknown value {v:?}").into(),
    ))
}

#[async_trait]
impl RequestStore for PgStore {
    async fn insert(&self, conn: Conn<'_>, r: &NewRequest<'_>) -> Result<(), DbError> {
        let mut g = conn.acquire().await?;
        sqlx::query(
            "INSERT INTO matchmaking_requests (id, user_id, mode, region, status, created_at) \
             VALUES ($1, $2, $3, $4, 'queued', $5)",
        )
        .bind(r.id)
        .bind(r.user_id)
        .bind(r.mode)
        .bind(r.region)
        .bind(r.created_at)
        .execute(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn get(
        &self,
        conn: Conn<'_>,
        id: Uuid,
        user: Uuid,
    ) -> Result<Option<RequestView>, DbError> {
        let row: Option<ViewRow> = first(
            conn,
            sqlx::query_as(
                "SELECT r.id, r.status, r.mode, r.region, r.created_at, r.match_id, r.slot, m.server_id, \
                 m.server_url, m.status AS match_status \
                 FROM matchmaking_requests r LEFT JOIN matchmaking_matches m ON m.id = r.match_id \
                 WHERE r.id = $1 AND r.user_id = $2",
            )
            .bind(id)
            .bind(user),
        )
        .await?;
        let Some(r) = row else { return Ok(None) };
        let status = RequestStatus::parse(&r.status).ok_or_else(|| bad_status(&r.status))?;
        let matched = match (
            r.match_id,
            r.slot,
            r.server_id,
            r.server_url,
            r.match_status,
        ) {
            (Some(match_id), Some(slot), Some(server_id), Some(server_url), Some(match_status)) => {
                Some(MatchedSlot {
                    match_id,
                    slot: slot as u8,
                    server_id,
                    server_url,
                    match_status,
                })
            }
            _ => None,
        };
        Ok(Some(RequestView {
            id: r.id,
            status,
            mode: r.mode,
            region: r.region,
            created_at: r.created_at,
            matched,
        }))
    }

    async fn cancel(&self, conn: Conn<'_>, id: Uuid, user: Uuid) -> Result<bool, DbError> {
        let mut g = conn.acquire().await?;
        let done = sqlx::query(
            "UPDATE matchmaking_requests SET status = 'cancelled', updated_at = now() \
             WHERE id = $1 AND user_id = $2 AND status = 'queued'",
        )
        .bind(id)
        .bind(user)
        .execute(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(done.rows_affected() == 1)
    }

    async fn slot_in(
        &self,
        conn: Conn<'_>,
        match_id: Uuid,
        user: Uuid,
    ) -> Result<Option<MatchedSlot>, DbError> {
        let row: Option<SlotRow> = first(
            conn,
            sqlx::query_as(
                "SELECT m.id AS match_id, r.slot, m.server_id, m.server_url, m.status AS match_status \
                 FROM matchmaking_requests r JOIN matchmaking_matches m ON m.id = r.match_id \
                 WHERE r.match_id = $1 AND r.user_id = $2 AND r.status = 'matched' AND r.slot IS NOT NULL",
            )
            .bind(match_id)
            .bind(user),
        )
        .await?;
        Ok(row.map(Into::into))
    }

    async fn queues(&self, conn: Conn<'_>) -> Result<Vec<(String, String)>, DbError> {
        let mut g = conn.acquire().await?;
        sqlx::query_as(
            "SELECT DISTINCT mode, region FROM matchmaking_requests WHERE status = 'queued'",
        )
        .fetch_all(&mut *g)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn lock_queue(
        &self,
        tx: &mut Tx<'_>,
        mode: &str,
        region: &str,
        limit: u8,
    ) -> Result<Vec<Queued>, DbError> {
        let rows: Vec<(Uuid, Uuid, DateTime<Utc>)> = sqlx::query_as(
            "SELECT id, user_id, created_at FROM matchmaking_requests \
             WHERE status = 'queued' AND mode = $1 AND region = $2 \
             ORDER BY created_at LIMIT $3 FOR UPDATE SKIP LOCKED",
        )
        .bind(mode)
        .bind(region)
        .bind(i64::from(limit))
        .fetch_all(tx.executor())
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows
            .into_iter()
            .map(|(id, user_id, created_at)| Queued {
                id,
                user_id,
                created_at,
            })
            .collect())
    }

    async fn insert_match(&self, tx: &mut Tx<'_>, m: &NewMatch<'_>) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO matchmaking_matches (id, mode, region, server_id, server_url, seed, status) \
             VALUES ($1, $2, $3, $4, $5, $6, 'live')",
        )
        .bind(m.id)
        .bind(m.mode)
        .bind(m.region)
        .bind(m.server_id)
        .bind(m.server_url)
        // The bits of the u64 seed, as Postgres has no unsigned bigint.
        .bind(m.seed as i64)
        .execute(tx.executor())
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn mark_matched(
        &self,
        tx: &mut Tx<'_>,
        match_id: Uuid,
        ids: &[Uuid],
    ) -> Result<(), DbError> {
        sqlx::query(
            "UPDATE matchmaking_requests r SET status = 'matched', match_id = $1, slot = (s.ord - 1)::smallint, \
             updated_at = now() FROM unnest($2::uuid[]) WITH ORDINALITY AS s(id, ord) WHERE r.id = s.id",
        )
        .bind(match_id)
        .bind(ids)
        .execute(tx.executor())
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn expire(&self, conn: Conn<'_>, before: DateTime<Utc>) -> Result<u64, DbError> {
        let mut g = conn.acquire().await?;
        let done = sqlx::query(
            "UPDATE matchmaking_requests SET status = 'expired', updated_at = now() \
             WHERE status = 'queued' AND created_at < $1",
        )
        .bind(before)
        .execute(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(done.rows_affected())
    }

    async fn open_matches(
        &self,
        conn: Conn<'_>,
        mode: &str,
        region: &str,
    ) -> Result<Vec<OpenMatch>, DbError> {
        let mut g = conn.acquire().await?;
        let rows: Vec<(Uuid, String, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT id, server_id, server_url, created_at FROM matchmaking_matches \
             WHERE status = 'live' AND mode = $1 AND region = $2 ORDER BY created_at LIMIT 64",
        )
        .bind(mode)
        .bind(region)
        .fetch_all(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows
            .into_iter()
            .map(|(id, server_id, server_url, created_at)| OpenMatch {
                id,
                server_id,
                server_url,
                created_at,
            })
            .collect())
    }

    async fn end_match(&self, conn: Conn<'_>, id: Uuid) -> Result<(), DbError> {
        let mut g = conn.acquire().await?;
        sqlx::query(
            "UPDATE matchmaking_matches SET status = 'ended', ended_at = now() \
             WHERE id = $1 AND status = 'live'",
        )
        .bind(id)
        .execute(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn insert_matched(
        &self,
        tx: &mut Tx<'_>,
        id: Uuid,
        user: Uuid,
        mode: &str,
        region: &str,
        match_id: Uuid,
        slot: u8,
    ) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO matchmaking_requests (id, user_id, mode, region, status, match_id, slot) \
             VALUES ($1, $2, $3, $4, 'matched', $5, $6)",
        )
        .bind(id)
        .bind(user)
        .bind(mode)
        .bind(region)
        .bind(match_id)
        .bind(i16::from(slot))
        .execute(tx.executor())
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }

    async fn slots_in(
        &self,
        conn: Conn<'_>,
        match_id: Uuid,
        user: Uuid,
    ) -> Result<Vec<OwnedSlot>, DbError> {
        #[derive(sqlx::FromRow)]
        struct Row {
            #[sqlx(flatten)]
            slot: SlotRow,
            mode: String,
            newest: bool,
        }
        let mut g = conn.acquire().await?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT m.id AS match_id, r.slot, m.server_id, m.server_url, m.status AS match_status, m.mode, \
             NOT EXISTS (SELECT 1 FROM matchmaking_requests o WHERE o.match_id = r.match_id \
               AND o.slot = r.slot AND o.status = 'matched' AND o.created_at > r.created_at) AS newest \
             FROM matchmaking_requests r JOIN matchmaking_matches m ON m.id = r.match_id \
             WHERE r.match_id = $1 AND r.user_id = $2 AND r.status = 'matched' AND r.slot IS NOT NULL \
             ORDER BY r.created_at DESC",
        )
        .bind(match_id)
        .bind(user)
        .fetch_all(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows
            .into_iter()
            .map(|r| OwnedSlot {
                slot: r.slot.into(),
                mode: r.mode,
                newest: r.newest,
            })
            .collect())
    }
}
