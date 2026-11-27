//! The member reads for a subscriptions module (none is in this repository). It answers in
//! the DTOs of `rb_mod_users_port`.

use std::sync::Arc;

use rb_kernel_core::AppError;
use rb_mod_users_port::subscriptions::SubscriptionAccount;

use super::UseCases;

/// Gives the subscriptions module the account behind a store notification.
pub struct SubscriptionsReadsProvider {
    cases: Arc<UseCases>,
}

impl SubscriptionsReadsProvider {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }

    /// The member's account, or `None` when there is no such member.
    pub async fn account(&self, user_id: &str) -> Result<Option<SubscriptionAccount>, AppError> {
        let rows = self
            .cases
            .repo
            .find_users(self.cases.db.conn(), &[user_id.to_string()])
            .await?;
        Ok(rows.into_iter().next().map(|u| SubscriptionAccount {
            status: u.status,
            deleted: u.deleted_at.is_some(),
            created_at: u.created_at,
            onboarding_completed_at: u.onboarding_completed_at,
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn subscription_account_repo() {
        use super::SubscriptionsReadsProvider;
        let Some((h, db)) = Harness::pg() else { return };
        let p = SubscriptionsReadsProvider::new(h.cases.clone());
        let id = seed_member(&db, "ACTIVE").await;
        let a = p.account(&id).await.unwrap().unwrap();
        assert_eq!((a.status.as_str(), a.deleted), ("ACTIVE", false));
        assert!(a.onboarding_completed_at.is_some());
        assert!(
            p.account(&rb_kernel_core::ids::new_string())
                .await
                .unwrap()
                .is_none()
        );
        assert!(p.account("not-a-uuid").await.unwrap().is_none());
        h.cases.delete_account(&id, None).await.unwrap();
        let a = p.account(&id).await.unwrap().unwrap();
        assert_eq!((a.status.as_str(), a.deleted), ("DELETED", true));
    }
}
