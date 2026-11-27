//! The staff-account reads of the moderation module: moderators carry no name, the console shows
//! their email. No moderation module is in this repository.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use rb_kernel_core::AppError;
use rb_kernel_db::{Conn, DbError};

use super::UseCases;

/// The one query of the moderation reads, part of [`super::Repository`].
#[async_trait]
pub trait StaffReads: Send + Sync {
    /// The emails of the staff accounts among `ids`, by id; a malformed id matches nothing.
    async fn staff_emails(
        &self,
        conn: Conn<'_>,
        ids: &[String],
    ) -> Result<HashMap<String, String>, DbError>;
}

/// The provider other modules adapt: the staff-account reads of moderation.
pub struct ModerationReadsProvider {
    cases: Arc<UseCases>,
}

impl ModerationReadsProvider {
    pub fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }
}

impl ModerationReadsProvider {
    /// The emails of the staff accounts among `ids`, by id; no ids is an empty map without a
    /// query.
    pub async fn staff_emails(&self, ids: &[String]) -> Result<HashMap<String, String>, AppError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        Ok(self
            .cases
            .repo
            .staff_emails(self.cases.db.conn(), ids)
            .await?)
    }
}
