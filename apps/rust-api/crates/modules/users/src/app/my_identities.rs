use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::AuthProvider;
use rb_mod_auth_port::UserIdentity;

use super::UseCases;

/// One linked sign-in method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberIdentity {
    pub id: String,
    pub provider: String,
    pub email: Option<String>,
    /// E.164, the PHONE identity only.
    pub phone: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl From<UserIdentity> for MemberIdentity {
    fn from(r: UserIdentity) -> Self {
        let phone =
            (r.provider == AuthProvider::Phone.as_str()).then(|| r.provider_user_id.clone());
        Self {
            id: r.id,
            provider: r.provider,
            email: r.email,
            phone,
            created_at: r.created_at,
        }
    }
}

impl UseCases {
    /// The member's sign-in methods, oldest first.
    pub async fn my_identities(&self, user_id: &str) -> Result<Vec<MemberIdentity>, AppError> {
        let rows = self
            .consumers
            .accounts
            .identities(self.db.conn(), user_id)
            .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn my_identities_rules() {
        use chrono::TimeDelta;
        let h = Harness::new();
        let at = h.clock.now();
        let identity =
            |id: &str, user: &str, provider: &str, subject: &str, email: Option<&str>, age: i64| {
                rb_mod_auth_port::UserIdentity {
                    id: id.into(),
                    user_id: user.into(),
                    provider: provider.into(),
                    provider_user_id: subject.into(),
                    email: email.map(Into::into),
                    email_verified: true,
                    refresh_token_enc: None,
                    client_id: None,
                    created_at: at - TimeDelta::days(age),
                    updated_at: at,
                }
            };
        {
            let mut all = h.accounts.identities.lock().unwrap();
            all.push(identity("i-phone", "u1", "PHONE", "+84912345678", None, 1));
            all.push(identity(
                "i-google",
                "u1",
                "GOOGLE",
                "g-sub",
                Some("a@x.test"),
                5,
            ));
            all.push(identity(
                "i-other",
                "u2",
                "GOOGLE",
                "g-2",
                Some("b@x.test"),
                9,
            ));
        }
        let got = h.cases.my_identities("u1").await.unwrap();
        let order: Vec<&str> = got.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            order,
            ["i-google", "i-phone"],
            "oldest first, own identities only"
        );
        assert_eq!(
            got[0].phone, None,
            "a subject is not a number off the PHONE identity"
        );
        assert_eq!(got[0].email.as_deref(), Some("a@x.test"));
        assert_eq!(got[1].phone.as_deref(), Some("+84912345678"));
    }
}
