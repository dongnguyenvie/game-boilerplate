//! The shared step of the four email / phone change use cases: the pending change kept in the cache
//! for [`CONTACT_CHANGE_TTL`] and the availability checks.

use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::Locale;
use rb_kernel_db::{ConstraintKind, DbError};
use serde::{Deserialize, Serialize};

use super::UseCases;
use crate::domain::identity_in_use;

/// A pending change of email or phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactChangeRequest {
    pub resend_available_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// What the cache keeps between the request and the confirmation.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PendingChange {
    pub challenge_id: String,
    pub value: String,
}

pub(super) fn email_change_key(user_id: &str) -> String {
    format!("email-change:{user_id}")
}

pub(super) fn phone_change_key(user_id: &str) -> String {
    format!("phone-change:{user_id}")
}

/// The requested locale, else the member's own, as one of the two supported.
pub(super) fn chosen_locale(requested: Option<Locale>, own: &str) -> Locale {
    requested.unwrap_or_else(|| locale_of(own))
}

pub(super) fn locale_of(s: &str) -> Locale {
    if s == Locale::Vi.as_str() {
        Locale::Vi
    } else {
        Locale::En
    }
}

/// A unique violation of the users row is `IDENTITY_IN_USE`.
pub(super) fn unique_to_in_use(e: DbError) -> AppError {
    if e.constraint_kind() == Some(ConstraintKind::Unique) {
        identity_in_use()
    } else {
        e.into()
    }
}

impl UseCases {
    pub(super) async fn pending_change(
        &self,
        key: &str,
    ) -> Result<Option<PendingChange>, AppError> {
        let raw = self.cache.get(key).await.map_err(AppError::internal)?;
        Ok(raw.and_then(|b| serde_json::from_slice(&b).ok()))
    }

    pub(super) async fn set_pending_change(
        &self,
        key: &str,
        p: &PendingChange,
    ) -> Result<(), AppError> {
        let bytes = serde_json::to_vec(p).map_err(AppError::internal)?;
        self.cache
            .set(key, &bytes, crate::domain::CONTACT_CHANGE_TTL)
            .await
            .map_err(AppError::internal)
    }

    /// The address must not belong to another member.
    pub(super) async fn assert_email_available(
        &self,
        user_id: &str,
        email: &str,
    ) -> Result<(), AppError> {
        let accounts = &self.consumers.accounts;
        if accounts.email_taken(self.db.conn(), user_id, email).await?
            || self
                .repo
                .email_taken(self.db.conn(), user_id, email)
                .await?
        {
            return Err(identity_in_use());
        }
        Ok(())
    }

    /// The number must not belong to another member.
    pub(super) async fn assert_phone_available(
        &self,
        user_id: &str,
        phone: &str,
    ) -> Result<(), AppError> {
        let accounts = &self.consumers.accounts;
        if accounts.phone_taken(self.db.conn(), user_id, phone).await? {
            return Err(identity_in_use());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn email_available() {
        let h = Harness::new();
        h.cases
            .assert_email_available("u1", "free@example.test")
            .await
            .unwrap();

        h.repo
            .taken_emails
            .lock()
            .unwrap()
            .insert("users-row@example.test".into());
        let e = h
            .cases
            .assert_email_available("u1", "users-row@example.test")
            .await
            .unwrap_err();
        assert_eq!(
            (e.status(), e.code()),
            (409, rb_kernel_core::codes::IDENTITY_IN_USE)
        );

        h.accounts
            .taken_emails
            .lock()
            .unwrap()
            .insert("identity@example.test".into());
        let e = h
            .cases
            .assert_email_available("u1", "identity@example.test")
            .await
            .unwrap_err();
        assert_eq!(e.code(), rb_kernel_core::codes::IDENTITY_IN_USE);
    }

    #[tokio::test]
    async fn phone_available() {
        let h = Harness::new();
        h.cases
            .assert_phone_available("u1", "+84900000001")
            .await
            .unwrap();
        h.accounts
            .taken_phones
            .lock()
            .unwrap()
            .insert("+84900000003".into());
        let e = h
            .cases
            .assert_phone_available("u1", "+84900000003")
            .await
            .unwrap_err();
        assert_eq!(
            (e.status(), e.code()),
            (409, rb_kernel_core::codes::IDENTITY_IN_USE)
        );
    }
}
