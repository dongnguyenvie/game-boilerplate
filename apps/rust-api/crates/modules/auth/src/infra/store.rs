//! The sqlx repository of `sessions` and `consents`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::ids;
use rb_kernel_db::{Conn, DbError, first};

use crate::app::Repository;
use crate::domain::{Consent, Identity, Session};

/// Postgres implementation of [`Repository`]. Stateless: the connection comes in as a [`Conn`].
pub struct PgStore;

/// Every column of `sessions`; ids are cast to text.
const SESSION_COLUMNS: &str = "id::text AS id, user_id::text AS user_id, device_id, device_name, \
    platform, app_version, refresh_token_hash, previous_refresh_token_hash, expires_at, \
    last_used_at, revoked_at, ip, user_agent, created_at, updated_at";

/// A row of `sessions`.
#[derive(sqlx::FromRow)]
struct SessionRow {
    id: String,
    user_id: String,
    device_id: String,
    device_name: Option<String>,
    platform: String,
    app_version: Option<String>,
    refresh_token_hash: String,
    previous_refresh_token_hash: Option<String>,
    expires_at: DateTime<Utc>,
    last_used_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
    ip: Option<String>,
    user_agent: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<SessionRow> for Session {
    fn from(r: SessionRow) -> Self {
        Self {
            id: r.id,
            user_id: r.user_id,
            device_id: r.device_id,
            device_name: r.device_name,
            platform: r.platform,
            app_version: r.app_version,
            refresh_token_hash: r.refresh_token_hash,
            previous_refresh_token_hash: r.previous_refresh_token_hash,
            expires_at: r.expires_at,
            last_used_at: r.last_used_at,
            revoked_at: r.revoked_at,
            ip: r.ip,
            user_agent: r.user_agent,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

async fn exec(
    conn: Conn<'_>,
    q: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
) -> Result<u64, DbError> {
    let mut guard = conn.acquire().await?;
    Ok(q.execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?
        .rows_affected())
}

/// Takes the member's identity advisory lock on `g` (released when the transaction ends).
async fn lock(g: &mut sqlx::PgConnection, user_id: &str) -> Result<(), DbError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("identities:{user_id}"))
        .execute(g)
        .await
        .map_err(DbError::from_sqlx)?;
    Ok(())
}

/// Every column of `identities`; ids are cast to text.
const IDENTITY_COLUMNS: &str = "id::text AS id, user_id::text AS user_id, provider, \
    provider_user_id, email, email_verified, refresh_token_enc, client_id, created_at, updated_at";

/// A row of `identities`.
#[derive(sqlx::FromRow)]
struct IdentityRow {
    id: String,
    user_id: String,
    provider: String,
    provider_user_id: String,
    email: Option<String>,
    email_verified: bool,
    refresh_token_enc: Option<String>,
    client_id: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<IdentityRow> for Identity {
    fn from(r: IdentityRow) -> Self {
        Self {
            id: r.id,
            user_id: r.user_id,
            provider: r.provider,
            provider_user_id: r.provider_user_id,
            email: r.email,
            email_verified: r.email_verified,
            refresh_token_enc: r.refresh_token_enc,
            client_id: r.client_id,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// The query of one session row matching `clause`.
fn session_sql(clause: &str) -> String {
    format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE {clause} LIMIT 1")
}

#[async_trait]
impl Repository for PgStore {
    async fn create_session(
        &self,
        conn: Conn<'_>,
        row: &Session,
        max: usize,
    ) -> Result<Vec<String>, DbError> {
        let mut guard = conn.acquire().await?;
        let replaced: Vec<String> = sqlx::query_scalar(
            "DELETE FROM sessions WHERE user_id = $1::uuid AND device_id = $2 RETURNING id::text",
        )
        .bind(&row.user_id)
        .bind(&row.device_id)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        let active: Vec<String> = sqlx::query_scalar(
            "SELECT id::text FROM sessions WHERE user_id = $1::uuid AND revoked_at IS NULL \
             AND expires_at > $2 ORDER BY last_used_at ASC",
        )
        .bind(&row.user_id)
        .bind(row.created_at)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        let keep = max.saturating_sub(1);
        let overflow = active[..active.len().saturating_sub(keep)].to_vec();
        if !overflow.is_empty() {
            sqlx::query(
                "UPDATE sessions SET revoked_at = $2, updated_at = $2 WHERE id = ANY($1::uuid[])",
            )
            .bind(&overflow)
            .bind(row.created_at)
            .execute(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        }
        sqlx::query(
            "INSERT INTO sessions (id, user_id, device_id, device_name, platform, app_version, \
             refresh_token_hash, previous_refresh_token_hash, expires_at, last_used_at, revoked_at, \
             ip, user_agent, created_at, updated_at) VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, \
             $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        )
        .bind(&row.id)
        .bind(&row.user_id)
        .bind(&row.device_id)
        .bind(&row.device_name)
        .bind(&row.platform)
        .bind(&row.app_version)
        .bind(&row.refresh_token_hash)
        .bind(&row.previous_refresh_token_hash)
        .bind(row.expires_at)
        .bind(row.last_used_at)
        .bind(row.revoked_at)
        .bind(&row.ip)
        .bind(&row.user_agent)
        .bind(row.created_at)
        .bind(row.updated_at)
        .execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        let mut dropped = replaced;
        dropped.extend(overflow);
        Ok(dropped)
    }

    async fn find_session(&self, conn: Conn<'_>, id: &str) -> Result<Option<Session>, DbError> {
        if !ids::valid(id) {
            return Ok(None);
        }
        let sql = session_sql("id = $1::uuid");
        let q = sqlx::query_as::<_, SessionRow>(&sql).bind(id);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn find_session_by_refresh_hash(
        &self,
        conn: Conn<'_>,
        hash: &str,
    ) -> Result<Option<Session>, DbError> {
        let sql = session_sql("refresh_token_hash = $1 OR previous_refresh_token_hash = $1");
        let q = sqlx::query_as::<_, SessionRow>(&sql).bind(hash);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn find_live_session(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Session>, DbError> {
        if !ids::valid(id) {
            return Ok(None);
        }
        let sql = session_sql("id = $1::uuid AND revoked_at IS NULL AND expires_at > $2");
        let q = sqlx::query_as::<_, SessionRow>(&sql).bind(id).bind(now);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn rotate_session(
        &self,
        conn: Conn<'_>,
        row: &Session,
        old_hash: &str,
    ) -> Result<bool, DbError> {
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE sessions SET previous_refresh_token_hash = $2, refresh_token_hash = $3, \
                 expires_at = $4, last_used_at = $5, ip = $6, user_agent = $7, updated_at = $5 \
                 WHERE id = $1::uuid AND refresh_token_hash = $2 AND revoked_at IS NULL",
            )
            .bind(&row.id)
            .bind(old_hash)
            .bind(&row.refresh_token_hash)
            .bind(row.expires_at)
            .bind(row.last_used_at)
            .bind(&row.ip)
            .bind(&row.user_agent),
        )
        .await?;
        Ok(n == 1)
    }

    async fn revoke_session(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        if !ids::valid(id) {
            return Ok(());
        }
        exec(
            conn,
            sqlx::query(
                "UPDATE sessions SET revoked_at = $2, updated_at = $2 \
                 WHERE id = $1::uuid AND revoked_at IS NULL",
            )
            .bind(id)
            .bind(now),
        )
        .await?;
        Ok(())
    }

    async fn revoke_own_session(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        if !ids::valid(id) {
            return Ok(false);
        }
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE sessions SET revoked_at = $3, updated_at = $3 \
                 WHERE id = $1::uuid AND user_id = $2::uuid AND revoked_at IS NULL",
            )
            .bind(id)
            .bind(user_id)
            .bind(now),
        )
        .await?;
        Ok(n > 0)
    }

    async fn revoke_all_sessions(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_scalar(
            "UPDATE sessions SET revoked_at = $2, updated_at = $2 \
             WHERE user_id = $1::uuid AND revoked_at IS NULL RETURNING id::text",
        )
        .bind(user_id)
        .bind(now)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn list_active_sessions(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<Session>, DbError> {
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE user_id = $1::uuid \
             AND revoked_at IS NULL AND expires_at > $2 ORDER BY last_used_at DESC"
        );
        let mut guard = conn.acquire().await?;
        let rows: Vec<SessionRow> = sqlx::query_as(&sql)
            .bind(user_id)
            .bind(now)
            .fetch_all(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn has_consent(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        document: &str,
        version: &str,
    ) -> Result<bool, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM consents WHERE user_id = $1::uuid AND document = $2 \
             AND version = $3)",
        )
        .bind(user_id)
        .bind(document)
        .bind(version)
        .fetch_one(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn create_consents(&self, conn: Conn<'_>, rows: &[Consent]) -> Result<(), DbError> {
        let mut guard = conn.acquire().await?;
        for c in rows {
            sqlx::query(
                "INSERT INTO consents (id, user_id, document, version, accepted_at, ip, \
                 user_agent, platform, app_version, created_at) VALUES ($1::uuid, $2::uuid, $3, \
                 $4, $5, $6, $7, $8, $9, $10)",
            )
            .bind(&c.id)
            .bind(&c.user_id)
            .bind(&c.document)
            .bind(&c.version)
            .bind(c.accepted_at)
            .bind(&c.ip)
            .bind(&c.user_agent)
            .bind(&c.platform)
            .bind(&c.app_version)
            .bind(c.created_at)
            .execute(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        }
        Ok(())
    }

    async fn shares_device(&self, conn: Conn<'_>, a: &str, b: &str) -> Result<bool, DbError> {
        if !ids::valid(a) || !ids::valid(b) {
            return Ok(false);
        }
        let mut guard = conn.acquire().await?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sessions x JOIN sessions y ON y.device_id = x.device_id \
             WHERE x.user_id = $1::uuid AND y.user_id = $2::uuid)",
        )
        .bind(a)
        .bind(b)
        .fetch_one(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn user_ids_by_subject(
        &self,
        conn: Conn<'_>,
        subject: &str,
    ) -> Result<Vec<String>, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_scalar("SELECT user_id::text FROM identities WHERE provider_user_id = $1")
            .bind(subject)
            .fetch_all(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)
    }

    async fn find_identity(
        &self,
        conn: Conn<'_>,
        provider: &str,
        subject: &str,
    ) -> Result<Option<Identity>, DbError> {
        let sql = format!(
            "SELECT {IDENTITY_COLUMNS} FROM identities WHERE provider = $1 \
             AND provider_user_id = $2 LIMIT 1"
        );
        let q = sqlx::query_as::<_, IdentityRow>(&sql)
            .bind(provider)
            .bind(subject);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn find_identity_by_verified_email(
        &self,
        conn: Conn<'_>,
        email: &str,
    ) -> Result<Option<Identity>, DbError> {
        let sql = format!(
            "SELECT {IDENTITY_COLUMNS} FROM identities WHERE email = $1 AND email_verified LIMIT 1"
        );
        let q = sqlx::query_as::<_, IdentityRow>(&sql).bind(email);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn create_identity(&self, conn: Conn<'_>, row: &Identity) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query(
                "INSERT INTO identities (id, user_id, provider, provider_user_id, email, \
                 email_verified, refresh_token_enc, client_id, created_at, updated_at) VALUES \
                 ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, $9, $10)",
            )
            .bind(&row.id)
            .bind(&row.user_id)
            .bind(&row.provider)
            .bind(&row.provider_user_id)
            .bind(&row.email)
            .bind(row.email_verified)
            .bind(&row.refresh_token_enc)
            .bind(&row.client_id)
            .bind(row.created_at)
            .bind(row.updated_at),
        )
        .await?;
        Ok(())
    }

    async fn list_identities(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<Identity>, DbError> {
        let sql = format!(
            "SELECT {IDENTITY_COLUMNS} FROM identities WHERE user_id = $1::uuid \
             ORDER BY created_at ASC"
        );
        let mut guard = conn.acquire().await?;
        let rows: Vec<IdentityRow> = sqlx::query_as(&sql)
            .bind(user_id)
            .fetch_all(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn lock_identities(&self, conn: Conn<'_>, user_id: &str) -> Result<(), DbError> {
        let mut g = conn.acquire().await?;
        lock(&mut g, user_id).await
    }

    async fn delete_identity(&self, conn: Conn<'_>, id: &str) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query("DELETE FROM identities WHERE id = $1::uuid").bind(id),
        )
        .await?;
        Ok(())
    }

    async fn set_email_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
        now: DateTime<Utc>,
    ) -> Result<String, DbError> {
        let mut g = conn.acquire().await?;
        lock(&mut g, user_id).await?;
        let current: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT id::text, email FROM identities WHERE user_id = $1::uuid \
             AND provider = 'EMAIL' LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        if let Some((id, previous)) = current {
            sqlx::query(
                "UPDATE identities SET provider_user_id = $1, email = $1, \
                 email_verified = true, updated_at = $2 WHERE id = $3::uuid",
            )
            .bind(email)
            .bind(now)
            .bind(id)
            .execute(&mut *g)
            .await
            .map_err(DbError::from_sqlx)?;
            return Ok(previous.unwrap_or_default());
        }
        sqlx::query(
            "INSERT INTO identities (id, user_id, provider, provider_user_id, email, \
             email_verified, created_at, updated_at) VALUES \
             ($1::uuid, $2::uuid, 'EMAIL', $3, $3, true, $4, $4)",
        )
        .bind(rb_kernel_core::ids::new_string())
        .bind(user_id)
        .bind(email)
        .bind(now)
        .execute(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(String::new())
    }

    async fn set_phone_identity(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
        now: DateTime<Utc>,
    ) -> Result<String, DbError> {
        let mut g = conn.acquire().await?;
        lock(&mut g, user_id).await?;
        let current: Option<(String, String)> = sqlx::query_as(
            "SELECT id::text, provider_user_id FROM identities WHERE user_id = $1::uuid \
             AND provider = 'PHONE' LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        if let Some((id, previous)) = current {
            sqlx::query(
                "UPDATE identities SET provider_user_id = $1, updated_at = $2 \
                 WHERE id = $3::uuid",
            )
            .bind(phone)
            .bind(now)
            .bind(id)
            .execute(&mut *g)
            .await
            .map_err(DbError::from_sqlx)?;
            return Ok(previous);
        }
        sqlx::query(
            "INSERT INTO identities (id, user_id, provider, provider_user_id, \
             email_verified, created_at, updated_at) VALUES \
             ($1::uuid, $2::uuid, 'PHONE', $3, false, $4, $4)",
        )
        .bind(rb_kernel_core::ids::new_string())
        .bind(user_id)
        .bind(phone)
        .bind(now)
        .execute(&mut *g)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(String::new())
    }

    async fn email_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
    ) -> Result<bool, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM identities WHERE user_id <> $1::uuid AND \
             ((provider = 'EMAIL' AND provider_user_id = $2) OR email = $2))",
        )
        .bind(user_id)
        .bind(email)
        .fetch_one(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn phone_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        phone: &str,
    ) -> Result<bool, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM identities WHERE provider = 'PHONE' AND \
             provider_user_id = $2 AND user_id <> $1::uuid)",
        )
        .bind(user_id)
        .bind(phone)
        .fetch_one(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn apple_grant_of(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Option<(String, String)>, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_as(
            "SELECT refresh_token_enc, client_id FROM identities WHERE user_id = $1::uuid \
             AND provider = 'APPLE' AND refresh_token_enc IS NOT NULL AND client_id IS NOT NULL \
             LIMIT 1",
        )
        .bind(user_id)
        .fetch_optional(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn purge_member(&self, conn: Conn<'_>, user_id: &str) -> Result<(), DbError> {
        let mut g = conn.acquire().await?;
        for sql in [
            "DELETE FROM sessions WHERE user_id = $1::uuid",
            "DELETE FROM identities WHERE user_id = $1::uuid",
            "DELETE FROM consents WHERE user_id = $1::uuid",
        ] {
            sqlx::query(sql)
                .bind(user_id)
                .execute(&mut *g)
                .await
                .map_err(DbError::from_sqlx)?;
        }
        Ok(())
    }
}
