//! The `users` reads the notifications module needs: the mail fields of members, the member of an
//! address, and the campaign audience. Runtime queries, `FromRow`.

use chrono::{DateTime, Utc};
use rb_kernel_db::{Conn, DbError};
use rb_mod_users_port::notifications::{MailAudienceMember, MailAudienceQuery, MailMember};

/// The columns of [`MailMember`].
#[derive(sqlx::FromRow)]
struct MailMemberRow {
    id: String,
    email: String,
    first_name: Option<String>,
    locale: String,
    status: String,
    deleted_at: Option<DateTime<Utc>>,
    is_active: bool,
}

/// The columns of [`MailAudienceMember`].
#[derive(sqlx::FromRow)]
struct MailAudienceRow {
    id: String,
    email: String,
    locale: String,
}

/// The user-side filter every campaign starts from.
const AUDIENCE_BASE: &str = "SELECT id::text AS id, email, locale FROM users WHERE deleted_at IS NULL \
     AND is_active AND status IN ('ONBOARDING', 'ACTIVE', 'PAUSED', 'HIDDEN') \
     AND email NOT LIKE '%.invalid'";

/// The mail fields of the users among `ids`.
pub(super) async fn mail_members(
    conn: Conn<'_>,
    ids: &[String],
) -> Result<Vec<MailMember>, DbError> {
    let valid: Vec<String> = ids
        .iter()
        .filter(|id| rb_kernel_core::ids::valid(id.as_str()))
        .cloned()
        .collect();
    if valid.is_empty() {
        return Ok(Vec::new());
    }
    let mut guard = conn.acquire().await?;
    let rows: Vec<MailMemberRow> = sqlx::query_as(
        "SELECT id::text AS id, email, first_name, locale, status, deleted_at, is_active \
         FROM users WHERE id = ANY($1::uuid[])",
    )
    .bind(&valid)
    .fetch_all(&mut *guard)
    .await
    .map_err(DbError::from_sqlx)?;
    Ok(rows
        .into_iter()
        .map(|r| MailMember {
            id: r.id,
            email: r.email,
            first_name: r.first_name,
            locale: r.locale,
            status: r.status,
            deleted_at: r.deleted_at,
            is_active: r.is_active,
        })
        .collect())
}

/// The id of the user with this address, ignoring case.
pub(super) async fn mail_member_id_by_email(
    conn: Conn<'_>,
    email: &str,
) -> Result<Option<String>, DbError> {
    let mut guard = conn.acquire().await?;
    sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM users WHERE lower(email) = lower($1) LIMIT 1",
    )
    .bind(email)
    .fetch_optional(&mut *guard)
    .await
    .map_err(DbError::from_sqlx)
}

/// The campaign audience for `q`, with an id above `after_id` (empty: no bound), in id order.
pub(super) async fn mail_audience(
    conn: Conn<'_>,
    q: &MailAudienceQuery,
    after_id: &str,
    limit: i64,
) -> Result<Vec<MailAudienceMember>, DbError> {
    // Placeholders are numbered in the order their values are bound below.
    let mut sql = String::from(AUDIENCE_BASE);
    let mut times: Vec<DateTime<Utc>> = Vec::new();
    let mut n = 0;
    if let Some(t) = q.inactive_before {
        n += 1;
        sql.push_str(&format!(
            " AND status <> 'ONBOARDING' AND onboarding_completed_at IS NOT NULL \
             AND COALESCE(last_active_at, onboarding_completed_at) < ${n}"
        ));
        times.push(t);
    }
    if let Some(t) = q.onboarding_created_before {
        n += 1;
        sql.push_str(&format!(" AND status = 'ONBOARDING' AND created_at < ${n}"));
        times.push(t);
    }
    if !after_id.is_empty() {
        n += 1;
        sql.push_str(&format!(" AND id > ${n}::uuid"));
    }
    n += 1;
    sql.push_str(&format!(" ORDER BY users.id LIMIT ${n}"));

    let mut query = sqlx::query_as::<_, MailAudienceRow>(&sql);
    for t in times {
        query = query.bind(t);
    }
    if !after_id.is_empty() {
        query = query.bind(after_id);
    }
    let mut guard = conn.acquire().await?;
    let rows = query
        .bind(limit)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
    Ok(rows
        .into_iter()
        .map(|r| MailAudienceMember {
            id: r.id,
            email: r.email,
            locale: r.locale,
        })
        .collect())
}
