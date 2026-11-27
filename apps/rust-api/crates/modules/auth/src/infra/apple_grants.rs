//! The Apple grant columns of `identities`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::enums::AuthProvider;
use rb_kernel_db::{Conn, DbError};

use super::PgStore;
use crate::app::AppleGrantStore;

#[async_trait]
impl AppleGrantStore for PgStore {
    async fn set_apple_grant(
        &self,
        conn: Conn<'_>,
        subject: &str,
        refresh_token_enc: &str,
        client_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        let mut guard = conn.acquire().await?;
        sqlx::query(
            "UPDATE identities SET refresh_token_enc = $3, client_id = $4, updated_at = $5 \
             WHERE provider = $1 AND provider_user_id = $2",
        )
        .bind(AuthProvider::Apple.as_str())
        .bind(subject)
        .bind(refresh_token_enc)
        .bind(client_id)
        .bind(now)
        .execute(&mut *guard)
        .await
        .map_err(DbError::from_sqlx)?;
        Ok(())
    }
}
