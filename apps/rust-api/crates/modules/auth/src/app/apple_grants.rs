//! The Apple grant of an identity: the exchanged refresh token is stored encrypted
//! on the member's Apple identity and revoked when the account is deleted.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_db::{Conn, DbError};
use rb_mod_auth_port::VerifiedIdentity;

use super::{AccountsProvider, UseCases};
use rb_kernel_core::enums::FacebookTokenKind;

/// The `identities` column pair of the grant.
#[async_trait]
pub trait AppleGrantStore: Send + Sync {
    /// Sets `refresh_token_enc` and `client_id` on the Apple identity of `subject`.
    async fn set_apple_grant(
        &self,
        conn: Conn<'_>,
        subject: &str,
        refresh_token_enc: &str,
        client_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), DbError>;
}

impl UseCases {
    /// Exchanges the sign-in authorization code and stores the grant; best effort, failures are
    /// logged.
    pub async fn store_apple_grant(
        &self,
        subject: &str,
        authorization_code: &str,
        client_id: &str,
    ) {
        let enc = self
            .idp
            .grants
            .exchange(authorization_code, client_id)
            .await;
        if enc.is_empty() {
            return;
        }
        let now = self.clock.now();
        if let Err(e) = self
            .grant_store
            .set_apple_grant(self.db.conn(), subject, &enc, client_id, now)
            .await
        {
            tracing::warn!(error = %e, "apple_grant_store_failed");
        }
    }

    /// Gives a stored grant back to Apple; an error asks for a retry.
    pub async fn revoke_apple_grant(
        &self,
        refresh_token_enc: &str,
        client_id: &str,
    ) -> Result<(), AppError> {
        self.idp
            .grants
            .revoke(refresh_token_enc, client_id)
            .await
            .map_err(AppError::internal)
    }
}

/// The identity part of the accounts provider the users module consumes (identity linking and
/// account deletion).
impl AccountsProvider {
    /// A Google ID token.
    pub async fn verify_google(&self, id_token: &str) -> Result<VerifiedIdentity, AppError> {
        self.cases.verify_google(id_token).await
    }

    /// An Apple identity token and its raw nonce.
    pub async fn verify_apple(
        &self,
        identity_token: &str,
        raw_nonce: &str,
    ) -> Result<VerifiedIdentity, AppError> {
        self.cases.verify_apple(identity_token, raw_nonce).await
    }

    /// A Facebook token of either kind.
    pub async fn verify_facebook(
        &self,
        token: &str,
        kind: FacebookTokenKind,
        nonce: &str,
    ) -> Result<VerifiedIdentity, AppError> {
        self.cases.verify_facebook(token, kind, nonce).await
    }

    /// Exchanges an authorization code and stores the grant (best effort).
    pub async fn store_apple_grant(
        &self,
        subject: &str,
        authorization_code: &str,
        client_id: &str,
    ) {
        self.cases
            .store_apple_grant(subject, authorization_code, client_id)
            .await;
    }

    /// Revokes a stored grant; an error asks for a retry.
    pub async fn revoke_apple_grant(
        &self,
        refresh_token_enc: &str,
        client_id: &str,
    ) -> Result<(), AppError> {
        self.cases
            .revoke_apple_grant(refresh_token_enc, client_id)
            .await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn store_best_effort() {
        let h = Harness::new();
        // the exchange answers nothing: nothing is stored
        h.cases.store_apple_grant("sub", "code", "com.app").await;
        assert_eq!(h.grants.exchange_calls.lock().unwrap().len(), 1);
        assert!(h.grant_store.stored.lock().unwrap().is_empty());
        // an answer is stored encrypted-as-given with the client id
        *h.grants.exchanged.lock().unwrap() = "enc".into();
        h.cases.store_apple_grant("sub", "code", "com.app").await;
        assert_eq!(
            h.grant_store.stored.lock().unwrap().clone(),
            vec![("sub".to_owned(), "enc".to_owned(), "com.app".to_owned())]
        );
        // a store error is logged, never raised
        h.grant_store.fail.store(true, Ordering::SeqCst);
        h.cases.store_apple_grant("sub2", "code", "com.app").await;
        assert_eq!(h.grant_store.stored.lock().unwrap().len(), 1);
    }
}
