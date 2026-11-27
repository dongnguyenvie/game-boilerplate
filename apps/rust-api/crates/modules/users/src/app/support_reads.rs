//! The member reads for a support module (none is in this repository). It answers in the DTOs
//! of `rb_mod_users_port`.

use std::collections::HashMap;
use std::sync::Arc;

use rb_kernel_core::AppError;
use rb_mod_users_port::support::SupportMember;

use super::UseCases;

/// Gives the support module the account email and first name of its requesters.
pub struct SupportReadsProvider {
    cases: Arc<UseCases>,
}

impl SupportReadsProvider {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }

    /// The account email and first name of the users among `ids`, keyed by id. One query.
    pub async fn members(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, SupportMember>, AppError> {
        let rows = self
            .cases
            .repo
            .find_users(self.cases.db.conn(), ids)
            .await?;
        Ok(rows
            .into_iter()
            .map(|u| {
                let email = (!u.email.is_empty()).then_some(u.email);
                (
                    u.id,
                    SupportMember {
                        email,
                        first_name: u.first_name,
                    },
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn support_members_repo() {
        use super::SupportReadsProvider;
        let Some((h, db)) = Harness::pg() else { return };
        let p = SupportReadsProvider::new(h.cases.clone());
        let named = seed_member(&db, "ACTIVE").await;
        // `users.email` is NOT NULL: an account without an address stores the empty string.
        rb_kernel_testkit::exec(&db, "DELETE FROM users WHERE email = ''", &[]).await;
        let bare = rb_kernel_testkit::seed_user(&db, "").await;
        let got = p
            .members(&[
                named.clone(),
                bare.clone(),
                rb_kernel_core::ids::new_string(),
            ])
            .await;
        rb_kernel_testkit::exec(
            &db,
            "DELETE FROM users WHERE id = $1::uuid",
            &[(&bare).into()],
        )
        .await;
        let got = got.unwrap();
        assert_eq!(got.len(), 2, "unknown ids are left out");
        assert!(got[&named].email.is_some());
        assert_eq!(got[&named].first_name.as_deref(), Some("Lan"));
        assert_eq!(got[&bare].email, None);
    }
}
