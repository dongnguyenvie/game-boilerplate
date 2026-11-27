//! The member counts of the dashboard metrics (`ActiveCounts`, `SignUpIDs`,
//! `OnboardingCompletions`).

use chrono::{DateTime, Duration, Utc};
use rb_kernel_db::{Conn, DbError};

/// DAU, WAU and MAU of the members last active up to the day starting at `start`.
pub async fn active_counts(
    conn: Conn<'_>,
    start: DateTime<Utc>,
) -> Result<(i64, i64, i64), DbError> {
    let mut guard = conn.acquire().await?;
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE last_active_at >= $1), \
         count(*) FILTER (WHERE last_active_at >= $2), count(*) \
         FROM users WHERE last_active_at >= $3",
    )
    .bind(start)
    .bind(start - Duration::days(6))
    .bind(start - Duration::days(29))
    .fetch_one(&mut *guard)
    .await
    .map_err(DbError::from_sqlx)
}

/// The members created in `[start, end)`.
pub async fn sign_up_ids(
    conn: Conn<'_>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Vec<String>, DbError> {
    let mut guard = conn.acquire().await?;
    sqlx::query_scalar("SELECT id::text FROM users WHERE created_at >= $1 AND created_at < $2")
        .bind(start)
        .bind(end)
        .fetch_all(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)
}

/// The members that finished onboarding in `[start, end)`.
pub async fn onboarding_completions(
    conn: Conn<'_>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<i64, DbError> {
    let mut guard = conn.acquire().await?;
    sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE onboarding_completed_at >= $1 \
         AND onboarding_completed_at < $2",
    )
    .bind(start)
    .bind(end)
    .fetch_one(&mut *guard)
    .await
    .map_err(DbError::from_sqlx)
}
