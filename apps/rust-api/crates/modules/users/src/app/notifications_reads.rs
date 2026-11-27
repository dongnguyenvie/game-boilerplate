//! The member reads for a notifications module (none is in this repository). It answers in
//! the DTOs of `rb_mod_users_port`.

use std::collections::HashMap;
use std::sync::Arc;

use rb_kernel_core::AppError;
use rb_mod_users_port::notifications::{MailAudienceMember, MailAudienceQuery, MailMember};

use super::UseCases;

/// Gives the notifications module the members it mails and the audience of a campaign.
pub struct NotificationsReadsProvider {
    cases: Arc<UseCases>,
}

impl NotificationsReadsProvider {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }

    /// The members among `ids`, keyed by id; an unknown id is missing. One query.
    pub async fn mail_members(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, MailMember>, AppError> {
        let rows = self
            .cases
            .repo
            .mail_members(self.cases.db.conn(), ids)
            .await?;
        Ok(rows.into_iter().map(|m| (m.id.clone(), m)).collect())
    }

    /// The id of the member with this address, ignoring case.
    pub async fn mail_member_id_by_email(&self, email: &str) -> Result<Option<String>, AppError> {
        Ok(self
            .cases
            .repo
            .mail_member_id_by_email(self.cases.db.conn(), email)
            .await?)
    }

    /// The members passing the user-side part of the campaign audience for `q`, with an id above `after_id` (empty:
    /// no bound), in id order.
    pub async fn mail_audience(
        &self,
        q: &MailAudienceQuery,
        after_id: &str,
        limit: i64,
    ) -> Result<Vec<MailAudienceMember>, AppError> {
        Ok(self
            .cases
            .repo
            .mail_audience(self.cases.db.conn(), q, after_id, limit)
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn mail_members_repo() {
        use super::NotificationsReadsProvider;
        let Some((h, db)) = Harness::pg() else { return };
        let p = NotificationsReadsProvider::new(h.cases.clone());
        let mail = format!("Mixed.{}@Example.test", rb_kernel_core::ids::new_string());
        let id = rb_kernel_testkit::seed_user(&db, &mail.to_lowercase()).await;
        let other = seed_member(&db, "ACTIVE").await;
        let got = p.mail_members(&[id.clone(), other.clone()]).await.unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[&id].id, id);
        assert_eq!(got[&id].email, mail.to_lowercase());
        assert_eq!(got[&other].first_name.as_deref(), Some("Lan"));
        assert_eq!(
            p.mail_member_id_by_email(&mail).await.unwrap(),
            Some(id.clone())
        );
        assert_eq!(
            p.mail_member_id_by_email(&mail.to_uppercase())
                .await
                .unwrap(),
            Some(id)
        );
        assert_eq!(
            p.mail_member_id_by_email("nobody@example.test")
                .await
                .unwrap(),
            None
        );
    }
}
