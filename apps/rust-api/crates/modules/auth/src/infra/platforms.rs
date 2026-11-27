//! The session platform reads of the dashboard metrics.

use chrono::{DateTime, Utc};
use rb_kernel_core::ids;
use rb_kernel_db::{Conn, DbError};

/// Members with a session used since `since`, per platform.
pub async fn active_users_by_platform(
    conn: Conn<'_>,
    since: DateTime<Utc>,
) -> Result<Vec<(String, i64)>, DbError> {
    let mut guard = conn.acquire().await?;
    sqlx::query_as(
        "SELECT platform, count(DISTINCT user_id) AS users FROM sessions \
         WHERE last_used_at >= $1 GROUP BY platform",
    )
    .bind(since)
    .fetch_all(&mut *guard)
    .await
    .map_err(DbError::from_sqlx)
}

/// The platform of each member's first session; a member without one is missing.
pub async fn first_platforms(
    conn: Conn<'_>,
    user_ids: &[String],
) -> Result<Vec<(String, String)>, DbError> {
    let valid: Vec<String> = user_ids
        .iter()
        .filter(|id| ids::valid(id.as_str()))
        .cloned()
        .collect();
    if valid.is_empty() {
        return Ok(Vec::new());
    }
    let mut guard = conn.acquire().await?;
    sqlx::query_as(
        "SELECT DISTINCT ON (sessions.user_id) user_id::text, platform FROM sessions \
         WHERE user_id = ANY($1::uuid[]) ORDER BY sessions.user_id, sessions.created_at ASC",
    )
    .bind(&valid)
    .fetch_all(&mut *guard)
    .await
    .map_err(DbError::from_sqlx)
}
