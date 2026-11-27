//! `adminAccounts` and what the account changes share: the storage trait, the target lookup and the
//! last-admin rule.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::{AppError, codes};
use rb_kernel_db::{Conn, DbError};

use super::UseCases;
use crate::domain::{Account, errors};

/// The storage of the staff account changes (Create, SetRole, Disable, Enable, ResetTotp,
/// CountOtherActiveAdmins). The writes that touch several rows run them on the one connection they
/// are given, so the caller passes a transaction. A malformed id finds nothing.
#[async_trait]
pub trait StaffRepository: Send + Sync {
    /// Every account, oldest first.
    async fn list_accounts(&self, conn: Conn<'_>) -> Result<Vec<Account>, DbError>;
    /// Inserts the account; a duplicate email is the `admin_accounts_email_key` violation.
    async fn create_account(
        &self,
        conn: Conn<'_>,
        a: &Account,
        created_by: &str,
    ) -> Result<(), DbError>;
    async fn set_role(
        &self,
        conn: Conn<'_>,
        id: &str,
        role: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError>;
    /// Disables the account and revokes its sessions.
    async fn disable_account(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError>;
    /// Reactivates the account and clears its lock.
    async fn enable_account(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError>;
    /// Clears the authenticator and the recovery codes and revokes the sessions.
    async fn reset_totp(
        &self,
        conn: Conn<'_>,
        id: &str,
        at: DateTime<Utc>,
    ) -> Result<Option<Account>, DbError>;
    /// The active admins besides `id`.
    async fn count_other_active_admins(&self, conn: Conn<'_>, id: &str) -> Result<i64, DbError>;
}

pub(super) fn invalid_email() -> AppError {
    AppError::bad_request(codes::INVALID_EMAIL, "")
}

pub(super) fn email_in_use() -> AppError {
    AppError::conflict(codes::EMAIL_IN_USE, "")
}

pub(super) fn self_change() -> AppError {
    AppError::forbidden(codes::SELF_CHANGE, "")
}

pub(super) fn last_admin() -> AppError {
    AppError::conflict(codes::LAST_ADMIN, "")
}

impl UseCases {
    /// Every staff account, oldest first (`admin:write`).
    pub async fn list_accounts(&self) -> Result<Vec<Account>, AppError> {
        Ok(self.staff.list_accounts(self.db.conn()).await?)
    }

    /// The account an admin changes, or `NOT_FOUND`.
    pub(super) async fn account_target(&self, id: &str) -> Result<Account, AppError> {
        self.repo
            .account(self.db.conn(), id)
            .await?
            .ok_or_else(errors::admin_not_found)
    }

    /// Refuses to demote or disable the last active admin.
    pub(super) async fn assert_other_active_admin(&self, id: &str) -> Result<(), AppError> {
        if self
            .staff
            .count_other_active_admins(self.db.conn(), id)
            .await?
            == 0
        {
            return Err(last_admin());
        }
        Ok(())
    }
}
