//! `StaffReads` on Postgres.

use std::collections::HashMap;

use async_trait::async_trait;
use rb_kernel_core::ids;
use rb_kernel_db::{Conn, DbError};

use super::PgStore;
use crate::app::StaffReads;

#[async_trait]
impl StaffReads for PgStore {
    async fn staff_emails(
        &self,
        conn: Conn<'_>,
        wanted: &[String],
    ) -> Result<HashMap<String, String>, DbError> {
        let valid: Vec<String> = wanted.iter().filter(|i| ids::valid(i)).cloned().collect();
        if valid.is_empty() {
            return Ok(HashMap::new());
        }
        let q = sqlx::query_as::<_, (String, String)>(
            "SELECT id::text, email FROM admin_accounts WHERE id = ANY($1::uuid[])",
        )
        .bind(valid);
        let mut guard = conn.acquire().await?;
        let rows = q.fetch_all(&mut *guard).await.map_err(DbError::from_sqlx)?;
        Ok(rows.into_iter().collect())
    }
}
