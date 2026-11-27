use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_db::{Conn, DbError, first};
use rb_mod_users_port::AuthMember;
use rb_mod_users_port::notifications::{MailAudienceMember, MailAudienceQuery, MailMember};

use super::notifications_reads;
use crate::app::{AdminUserQuery, DirectoryQuery, Repository};
use crate::domain::User;

/// Postgres implementation of [`Repository`]. Stateless: the connection comes in as a [`Conn`].
pub struct PgStore;

/// Every column the module reads; ids are cast to text.
const COLUMNS: &str = "id::text AS id, email, phone, name, status, suspended_until, first_name, \
    last_active_at, time_zone, locale, onboarding_completed_at, deleted_at, purge_after, \
    purged_at, deletion_reason, status_before_deletion, created_at, updated_at";

/// A row of `users`.
#[derive(sqlx::FromRow)]
struct UserRow {
    id: String,
    email: String,
    phone: Option<String>,
    name: Option<String>,
    status: String,
    suspended_until: Option<DateTime<Utc>>,
    first_name: Option<String>,
    last_active_at: Option<DateTime<Utc>>,
    time_zone: String,
    locale: String,
    onboarding_completed_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
    purge_after: Option<DateTime<Utc>>,
    purged_at: Option<DateTime<Utc>>,
    deletion_reason: Option<String>,
    status_before_deletion: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<UserRow> for User {
    fn from(r: UserRow) -> Self {
        Self {
            id: r.id,
            email: r.email,
            phone: r.phone,
            name: r.name,
            status: r.status,
            suspended_until: r.suspended_until,
            first_name: r.first_name,
            last_active_at: r.last_active_at,
            time_zone: r.time_zone,
            locale: r.locale,
            onboarding_completed_at: r.onboarding_completed_at,
            deleted_at: r.deleted_at,
            purge_after: r.purge_after,
            purged_at: r.purged_at,
            deletion_reason: r.deletion_reason,
            status_before_deletion: r.status_before_deletion,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// A `LIKE` pattern matching `s` literally: `\`, `%` and `_` escaped.
fn like_contains(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('%');
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// A `LIKE` pattern matching names that start with `s` literally.
fn like_prefix(s: &str) -> String {
    let mut out = like_contains(s);
    out.remove(0);
    out.pop();
    out.push('%');
    out
}

/// Runs one statement and returns the rows it changed.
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

#[async_trait]
impl Repository for PgStore {
    async fn find_user(&self, conn: Conn<'_>, id: &str) -> Result<Option<User>, DbError> {
        // A malformed id is no row: the uuid cast would fail the query instead.
        if !rb_kernel_core::ids::valid(id) {
            return Ok(None);
        }
        let row: Option<UserRow> = first(
            conn,
            sqlx::query_as(&format!("SELECT {COLUMNS} FROM users WHERE id = $1::uuid")).bind(id),
        )
        .await?;
        Ok(row.map(Into::into))
    }

    async fn find_users(&self, conn: Conn<'_>, ids: &[String]) -> Result<Vec<User>, DbError> {
        let valid: Vec<String> = ids
            .iter()
            .filter(|id| rb_kernel_core::ids::valid(id.as_str()))
            .cloned()
            .collect();
        if valid.is_empty() {
            return Ok(Vec::new());
        }
        let mut guard = conn.acquire().await?;
        let rows: Vec<UserRow> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM users WHERE id = ANY($1::uuid[])"
        ))
        .bind(&valid)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn mail_members(
        &self,
        conn: Conn<'_>,
        ids: &[String],
    ) -> Result<Vec<MailMember>, DbError> {
        notifications_reads::mail_members(conn, ids).await
    }

    async fn mail_member_id_by_email(
        &self,
        conn: Conn<'_>,
        email: &str,
    ) -> Result<Option<String>, DbError> {
        notifications_reads::mail_member_id_by_email(conn, email).await
    }

    async fn mail_audience(
        &self,
        conn: Conn<'_>,
        q: &MailAudienceQuery,
        after_id: &str,
        limit: i64,
    ) -> Result<Vec<MailAudienceMember>, DbError> {
        notifications_reads::mail_audience(conn, q, after_id, limit).await
    }

    async fn set_first_name(
        &self,
        conn: Conn<'_>,
        id: &str,
        first_name: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query("UPDATE users SET first_name = $2, updated_at = $3 WHERE id = $1::uuid")
                .bind(id)
                .bind(first_name)
                .bind(now),
        )
        .await?;
        Ok(())
    }

    async fn email_taken(
        &self,
        conn: Conn<'_>,
        user_id: &str,
        email: &str,
    ) -> Result<bool, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM users WHERE email = $2 AND id <> $1::uuid)",
        )
        .bind(user_id)
        .bind(email)
        .fetch_one(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn set_email(
        &self,
        conn: Conn<'_>,
        id: &str,
        email: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query("UPDATE users SET email = $2, updated_at = $3 WHERE id = $1::uuid")
                .bind(id)
                .bind(email)
                .bind(now),
        )
        .await?;
        Ok(())
    }

    async fn set_phone(
        &self,
        conn: Conn<'_>,
        id: &str,
        phone: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query("UPDATE users SET phone = $2, updated_at = $3 WHERE id = $1::uuid")
                .bind(id)
                .bind(phone)
                .bind(now),
        )
        .await?;
        Ok(())
    }

    async fn set_contact_after_unlink(
        &self,
        conn: Conn<'_>,
        id: &str,
        email: Option<&str>,
        clear_phone: bool,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query(
                "UPDATE users SET email = COALESCE($2, email), \
                 phone = CASE WHEN $3 THEN NULL ELSE phone END, updated_at = $4 \
                 WHERE id = $1::uuid",
            )
            .bind(id)
            .bind(email)
            .bind(clear_phone)
            .bind(now),
        )
        .await?;
        Ok(())
    }

    async fn set_locale(
        &self,
        conn: Conn<'_>,
        id: &str,
        locale: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query("UPDATE users SET locale = $2, updated_at = $3 WHERE id = $1::uuid")
                .bind(id)
                .bind(locale)
                .bind(now),
        )
        .await?;
        Ok(())
    }

    async fn complete_onboarding(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE users SET status = 'ACTIVE', onboarding_completed_at = $2, updated_at = $2 \
                 WHERE id = $1::uuid AND status = 'ONBOARDING' AND onboarding_completed_at IS NULL",
            )
            .bind(id)
            .bind(now),
        )
        .await?;
        Ok(n > 0)
    }

    async fn list_directory(
        &self,
        conn: Conn<'_>,
        q: &DirectoryQuery,
    ) -> Result<Vec<User>, DbError> {
        let mut sql =
            format!("SELECT {COLUMNS} FROM users WHERE status = 'ACTIVE' AND id <> $1::uuid");
        let mut n = 1;
        if !q.query.is_empty() {
            n += 1;
            sql.push_str(&format!(" AND first_name ILIKE ${n}"));
        }
        if q.after.is_some() {
            sql.push_str(&format!(
                " AND (users.created_at, users.id) < (${}::timestamptz, ${}::uuid)",
                n + 1,
                n + 2
            ));
            n += 2;
        }
        sql.push_str(&format!(
            " ORDER BY users.created_at DESC, users.id DESC LIMIT ${}",
            n + 1
        ));
        let mut query = sqlx::query_as::<_, UserRow>(&sql).bind(&q.viewer_id);
        if !q.query.is_empty() {
            query = query.bind(like_contains(&q.query));
        }
        if let Some((at, id)) = &q.after {
            query = query.bind(*at).bind(id);
        }
        let mut guard = conn.acquire().await?;
        let rows = query
            .bind(q.limit)
            .fetch_all(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn search_users(&self, conn: Conn<'_>, q: &AdminUserQuery) -> Result<Vec<User>, DbError> {
        let mut sql = format!("SELECT {COLUMNS} FROM users WHERE TRUE");
        let mut n = 0;
        let mut next = || {
            n += 1;
            n
        };
        if q.email.is_some() {
            sql.push_str(&format!(" AND email = ${}", next()));
        }
        if q.ids.is_some() {
            sql.push_str(&format!(" AND id = ANY(${}::uuid[])", next()));
        }
        let or_ids = !q.or_ids.is_empty();
        if !q.first_name_prefix.is_empty() {
            let like = next();
            if or_ids {
                sql.push_str(&format!(
                    " AND (first_name ILIKE ${like} OR id = ANY(${}::uuid[]))",
                    next()
                ));
            } else {
                sql.push_str(&format!(" AND first_name ILIKE ${like}"));
            }
        }
        match q.status.as_deref() {
            None | Some("") => {}
            Some("DELETED") => {
                sql.push_str(&format!(
                    " AND (status = ${} OR deleted_at IS NOT NULL)",
                    next()
                ));
            }
            Some(_) => sql.push_str(&format!(" AND status = ${} AND deleted_at IS NULL", next())),
        }
        if q.after_id.is_some() {
            sql.push_str(&format!(" AND id < ${}::uuid", next()));
        }
        sql.push_str(&format!(" ORDER BY users.id DESC LIMIT ${}", next()));
        let mut query = sqlx::query_as::<_, UserRow>(&sql);
        if let Some(email) = &q.email {
            query = query.bind(email);
        }
        if let Some(ids) = &q.ids {
            query = query.bind(ids);
        }
        if !q.first_name_prefix.is_empty() {
            query = query.bind(like_prefix(&q.first_name_prefix));
            if or_ids {
                query = query.bind(&q.or_ids);
            }
        }
        if let Some(status) = q.status.as_deref().filter(|s| !s.is_empty()) {
            query = query.bind(status);
        }
        if let Some(after) = &q.after_id {
            query = query.bind(after);
        }
        let mut guard = conn.acquire().await?;
        let rows = query
            .bind(q.limit)
            .fetch_all(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn create_auth_member(&self, conn: Conn<'_>, m: &AuthMember) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query(
                "INSERT INTO users (id, email, phone, name, status, suspended_until, deleted_at, \
                 purge_after, purged_at, onboarding_completed_at, created_at, updated_at) \
                 VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            )
            .bind(&m.id)
            .bind(&m.email)
            .bind(&m.phone)
            .bind(&m.name)
            .bind(&m.status)
            .bind(m.suspended_until)
            .bind(m.deleted_at)
            .bind(m.purge_after)
            .bind(m.purged_at)
            .bind(m.onboarding_completed_at)
            .bind(m.created_at)
            .bind(m.updated_at),
        )
        .await?;
        Ok(())
    }

    async fn set_auth_member_name(
        &self,
        conn: Conn<'_>,
        id: &str,
        name: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        exec(
            conn,
            sqlx::query("UPDATE users SET name = $2, updated_at = $3 WHERE id = $1::uuid")
                .bind(id)
                .bind(name)
                .bind(now),
        )
        .await?;
        Ok(())
    }

    async fn touch_last_active(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
        throttle: Duration,
    ) -> Result<(), DbError> {
        let window =
            chrono::Duration::from_std(throttle).unwrap_or_else(|_| chrono::Duration::zero());
        exec(
            conn,
            sqlx::query(
                "UPDATE users SET last_active_at = $2 WHERE id = $1::uuid \
                 AND (last_active_at IS NULL OR last_active_at < $3)",
            )
            .bind(id)
            .bind(now)
            .bind(now - window),
        )
        .await?;
        Ok(())
    }
    async fn mark_deleted(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
        purge_after: DateTime<Utc>,
        reason: Option<&str>,
    ) -> Result<bool, DbError> {
        // One statement: the old `status` is what `status_before_deletion` takes, and the row lock
        // makes two deletions at once delete once.
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE users SET status_before_deletion = status, status = 'DELETED', \
                 deleted_at = $2, purge_after = $3, deletion_reason = $4, updated_at = $2 \
                 WHERE id = $1::uuid AND status <> 'DELETED'",
            )
            .bind(id)
            .bind(now)
            .bind(purge_after)
            .bind(reason),
        )
        .await?;
        Ok(n > 0)
    }

    async fn restore(
        &self,
        conn: Conn<'_>,
        id: &str,
        status: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, DbError> {
        let n = exec(
            conn,
            sqlx::query(
                "UPDATE users SET status = $2, deleted_at = NULL, purge_after = NULL, \
                 deletion_reason = NULL, status_before_deletion = NULL, updated_at = $3 \
                 WHERE id = $1::uuid AND status = 'DELETED' AND purged_at IS NULL",
            )
            .bind(id)
            .bind(status)
            .bind(now),
        )
        .await?;
        Ok(n > 0)
    }

    async fn overdue_purges(
        &self,
        conn: Conn<'_>,
        before: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<(String, DateTime<Utc>)>, DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query_as::<_, (String, DateTime<Utc>)>(
            "SELECT id::text, purge_after FROM users WHERE status = 'DELETED' \
             AND purged_at IS NULL AND purge_after < $1 ORDER BY purge_after ASC LIMIT $2",
        )
        .bind(before)
        .bind(limit)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
    }

    async fn export_storage_keys(
        &self,
        conn: Conn<'_>,
        user_id: &str,
    ) -> Result<Vec<String>, DbError> {
        let mut guard = conn.acquire().await?;
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT storage_key FROM data_exports WHERE user_id = $1::uuid \
             AND storage_key IS NOT NULL",
        )
        .bind(user_id)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    async fn purge_user(
        &self,
        conn: Conn<'_>,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query("DELETE FROM data_exports WHERE user_id = $1::uuid")
            .bind(id)
            .execute(&mut *guard)
            .await
            .map_err(DbError::from_sqlx)?;
        sqlx::query(
            "UPDATE users SET email = $2, phone = NULL, name = NULL, first_name = NULL, \
             deletion_reason = NULL, purged_at = $3, updated_at = $3 WHERE id = $1::uuid",
        )
        .bind(id)
        .bind(crate::domain::purged_email(id))
        .bind(now)
        .execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::like_contains;

    #[test]
    fn like_escapes() {
        assert_eq!(like_contains("a%b_c\\"), "%a\\%b\\_c\\\\%");
    }
}
