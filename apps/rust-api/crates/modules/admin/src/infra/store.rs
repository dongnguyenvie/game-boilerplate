//! The sqlx repository of `admin_accounts`, `admin_sessions` and `admin_recovery_codes`. Ids are
//! bound as text and cast to uuid; a malformed id finds nothing.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::ids;
use rb_kernel_db::{Conn, DbError, first};

use crate::app::Repository;
use crate::domain::{Account, NewSession, Session};

/// Postgres implementation of [`Repository`]. Stateless: the connection comes in as a [`Conn`].
pub struct PgStore;

pub(super) const ACCOUNT_COLUMNS: &str = "id::text AS id, email, password_hash, must_change_password, role, \
    status, totp_secret_enc, totp_pending_enc, totp_enabled_at, failed_attempts, \
    failed_window_start, locked_until, last_sign_in_at, created_at, updated_at";

const SESSION_COLUMNS: &str = "id::text AS id, admin_id::text AS admin_id, refresh_token_hash, \
    previous_refresh_token_hash, expires_at, revoked_at, last_used_at, ip, user_agent, created_at";

#[derive(sqlx::FromRow)]
pub(super) struct AccountRow {
    id: String,
    email: String,
    password_hash: String,
    must_change_password: bool,
    role: String,
    status: String,
    totp_secret_enc: Option<String>,
    totp_pending_enc: Option<String>,
    totp_enabled_at: Option<DateTime<Utc>>,
    failed_attempts: i32,
    failed_window_start: Option<DateTime<Utc>>,
    locked_until: Option<DateTime<Utc>>,
    last_sign_in_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<AccountRow> for Account {
    fn from(r: AccountRow) -> Self {
        Self {
            id: r.id,
            email: r.email,
            password_hash: r.password_hash,
            must_change_password: r.must_change_password,
            role: r.role,
            status: r.status,
            totp_secret_enc: r.totp_secret_enc,
            totp_pending_enc: r.totp_pending_enc,
            totp_enabled_at: r.totp_enabled_at,
            failed_attempts: r.failed_attempts,
            failed_window_start: r.failed_window_start,
            locked_until: r.locked_until,
            last_sign_in_at: r.last_sign_in_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    id: String,
    admin_id: String,
    refresh_token_hash: String,
    previous_refresh_token_hash: Option<String>,
    expires_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
    last_used_at: DateTime<Utc>,
    ip: Option<String>,
    user_agent: Option<String>,
    created_at: DateTime<Utc>,
}

impl From<SessionRow> for Session {
    fn from(r: SessionRow) -> Self {
        Self {
            id: r.id,
            admin_id: r.admin_id,
            refresh_token_hash: r.refresh_token_hash,
            previous_refresh_token_hash: r.previous_refresh_token_hash,
            expires_at: r.expires_at,
            revoked_at: r.revoked_at,
            last_used_at: r.last_used_at,
            ip: r.ip,
            user_agent: r.user_agent,
            created_at: r.created_at,
        }
    }
}

type Query<'q> = sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>;

async fn exec(conn: Conn<'_>, q: Query<'_>) -> Result<u64, DbError> {
    let mut guard = conn.acquire().await?;
    Ok(q.execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?
        .rows_affected())
}

pub(super) async fn run(g: &mut sqlx::PgConnection, q: Query<'_>) -> Result<u64, DbError> {
    Ok(q.execute(g)
        .await
        .map_err(DbError::from_sqlx)?
        .rows_affected())
}

pub(super) fn account_sql(filter: &str) -> String {
    format!("SELECT {ACCOUNT_COLUMNS} FROM admin_accounts WHERE {filter} LIMIT 1")
}

#[async_trait]
impl Repository for PgStore {
    async fn account(&self, conn: Conn<'_>, id: &str) -> Result<Option<Account>, DbError> {
        if !ids::valid(id) {
            return Ok(None);
        }
        let sql = account_sql("id = $1::uuid");
        let q = sqlx::query_as::<_, AccountRow>(&sql).bind(id);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn account_by_email(
        &self,
        conn: Conn<'_>,
        email: &str,
    ) -> Result<Option<Account>, DbError> {
        let sql = account_sql("email = $1");
        let q = sqlx::query_as::<_, AccountRow>(&sql).bind(email);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn count_failure(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
        floor: DateTime<Utc>,
    ) -> Result<Option<i32>, DbError> {
        if !ids::valid(id) {
            return Ok(None);
        }
        let q = sqlx::query_scalar::<_, i32>(
            "UPDATE admin_accounts SET \
             failed_attempts = CASE WHEN failed_window_start > $2 THEN failed_attempts + 1 ELSE 1 END, \
             failed_window_start = CASE WHEN failed_window_start > $2 THEN failed_window_start ELSE $3 END, \
             updated_at = $3 \
             WHERE id = $1::uuid RETURNING failed_attempts",
        )
        .bind(id)
        .bind(floor)
        .bind(now);
        let mut guard = conn.acquire().await?;
        q.fetch_optional(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)
    }

    async fn lock(
        &self,
        conn: Conn<'_>,
        id: &str,
        until: DateTime<Utc>,
        at: DateTime<Utc>,
    ) -> Result<(), DbError> {
        if !ids::valid(id) {
            return Ok(());
        }
        exec(
            conn,
            sqlx::query(
                "UPDATE admin_accounts SET failed_attempts = 0, failed_window_start = NULL, \
                 locked_until = $2, updated_at = $3 WHERE id = $1::uuid",
            )
            .bind(id)
            .bind(until)
            .bind(at),
        )
        .await?;
        Ok(())
    }

    async fn claim_totp_step(&self, conn: Conn<'_>, id: &str, step: i64) -> Result<bool, DbError> {
        if !ids::valid(id) {
            return Ok(false);
        }
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE admin_accounts SET totp_last_step = $2 \
                 WHERE id = $1::uuid AND (totp_last_step IS NULL OR totp_last_step < $2)",
            )
            .bind(id)
            .bind(step),
        )
        .await?;
        Ok(n == 1)
    }

    async fn use_recovery_code(
        &self,
        conn: Conn<'_>,
        admin_id: &str,
        code_hash: &str,
        at: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        if !ids::valid(admin_id) {
            return Ok(false);
        }
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE admin_recovery_codes SET used_at = $3 \
                 WHERE admin_id = $1::uuid AND code_hash = $2 AND used_at IS NULL",
            )
            .bind(admin_id)
            .bind(code_hash)
            .bind(at),
        )
        .await?;
        Ok(n == 1)
    }

    async fn save_pending_totp(
        &self,
        conn: Conn<'_>,
        id: &str,
        secret_enc: &str,
        at: DateTime<Utc>,
    ) -> Result<(), DbError> {
        if !ids::valid(id) {
            return Ok(());
        }
        exec(
            conn,
            sqlx::query(
                "UPDATE admin_accounts SET totp_pending_enc = $2, updated_at = $3 \
                 WHERE id = $1::uuid",
            )
            .bind(id)
            .bind(secret_enc)
            .bind(at),
        )
        .await?;
        Ok(())
    }

    async fn enable_totp(
        &self,
        conn: Conn<'_>,
        id: &str,
        secret_enc: &str,
        code_hashes: &[String],
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError> {
        if !ids::valid(id) {
            return Ok(None);
        }
        let mut g = conn.acquire().await?;
        run(
            &mut g,
            sqlx::query("DELETE FROM admin_recovery_codes WHERE admin_id = $1::uuid").bind(id),
        )
        .await?;
        for h in code_hashes {
            run(
                &mut g,
                sqlx::query(
                    "INSERT INTO admin_recovery_codes (id, admin_id, code_hash, created_at) \
                     VALUES ($1, $2::uuid, $3, $4)",
                )
                .bind(ids::new())
                .bind(id)
                .bind(h)
                .bind(at),
            )
            .await?;
        }
        run(
            &mut g,
            sqlx::query(
                "UPDATE admin_accounts SET totp_secret_enc = $2, totp_pending_enc = NULL, \
                 totp_enabled_at = $3, updated_at = $3 WHERE id = $1::uuid",
            )
            .bind(id)
            .bind(secret_enc)
            .bind(at),
        )
        .await?;
        let sql = account_sql("id = $1::uuid");
        let row = sqlx::query_as::<_, AccountRow>(&sql)
            .bind(id)
            .fetch_optional(&mut *g)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(row.map(Into::into))
    }

    async fn create_session(&self, conn: Conn<'_>, s: &NewSession) -> Result<(), DbError> {
        let mut g = conn.acquire().await?;
        run(
            &mut g,
            sqlx::query(
                "UPDATE admin_accounts SET last_sign_in_at = $2, failed_attempts = 0, \
                 failed_window_start = NULL, locked_until = NULL, updated_at = $2 \
                 WHERE id = $1::uuid",
            )
            .bind(&s.admin_id)
            .bind(s.at),
        )
        .await?;
        run(
            &mut g,
            sqlx::query(
                "INSERT INTO admin_sessions (id, admin_id, refresh_token_hash, expires_at, \
                 last_used_at, ip, user_agent, created_at) \
                 VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $5)",
            )
            .bind(&s.id)
            .bind(&s.admin_id)
            .bind(&s.refresh_token_hash)
            .bind(s.expires_at)
            .bind(s.at)
            .bind(&s.ip)
            .bind(&s.user_agent),
        )
        .await?;
        Ok(())
    }

    async fn session_by_refresh_hash(
        &self,
        conn: Conn<'_>,
        hash: &str,
    ) -> Result<Option<Session>, DbError> {
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM admin_sessions \
             WHERE refresh_token_hash = $1 OR previous_refresh_token_hash = $1 LIMIT 1"
        );
        let q = sqlx::query_as::<_, SessionRow>(&sql).bind(hash);
        Ok(first(conn, q).await?.map(Into::into))
    }

    async fn rotate_session(
        &self,
        conn: Conn<'_>,
        id: &str,
        old_hash: &str,
        new_hash: &str,
        at: DateTime<Utc>,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<bool, DbError> {
        if !ids::valid(id) {
            return Ok(false);
        }
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE admin_sessions SET previous_refresh_token_hash = $2, \
                 refresh_token_hash = $3, last_used_at = $4, ip = $5, user_agent = $6 \
                 WHERE id = $1::uuid AND refresh_token_hash = $2 AND revoked_at IS NULL",
            )
            .bind(id)
            .bind(old_hash)
            .bind(new_hash)
            .bind(at)
            .bind(ip)
            .bind(user_agent),
        )
        .await?;
        Ok(n == 1)
    }

    async fn revoke_session(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<(), DbError> {
        if !ids::valid(id) {
            return Ok(());
        }
        exec(
            conn,
            sqlx::query(
                "UPDATE admin_sessions SET revoked_at = $2 WHERE id = $1::uuid AND revoked_at IS NULL",
            )
            .bind(id)
            .bind(at),
        )
        .await?;
        Ok(())
    }

    async fn session_live(
        &self,
        conn: Conn<'_>,
        session_id: &str,
        admin_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        if !ids::valid(session_id) || !ids::valid(admin_id) {
            return Ok(false);
        }
        let q = sqlx::query_scalar::<_, i32>(
            "SELECT 1 FROM admin_sessions WHERE id = $1::uuid AND admin_id = $2::uuid \
             AND revoked_at IS NULL AND expires_at > $3 LIMIT 1",
        )
        .bind(session_id)
        .bind(admin_id)
        .bind(now);
        let mut guard = conn.acquire().await?;
        let hit = q
            .fetch_optional(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(hit.is_some())
    }

    async fn change_password(
        &self,
        conn: Conn<'_>,
        admin_id: &str,
        keep_session_id: &str,
        hash: &str,
        at: DateTime<Utc>,
    ) -> Result<(), DbError> {
        if !ids::valid(admin_id) {
            return Ok(());
        }
        let mut g = conn.acquire().await?;
        run(
            &mut g,
            sqlx::query(
                "UPDATE admin_accounts SET password_hash = $2, must_change_password = false, \
                 updated_at = $3 WHERE id = $1::uuid",
            )
            .bind(admin_id)
            .bind(hash)
            .bind(at),
        )
        .await?;
        run(
            &mut g,
            sqlx::query(
                "UPDATE admin_sessions SET revoked_at = $3 \
                 WHERE admin_id = $1::uuid AND revoked_at IS NULL AND id::text <> $2",
            )
            .bind(admin_id)
            .bind(keep_session_id)
            .bind(at),
        )
        .await?;
        Ok(())
    }
}
