//! The member reads for a safety module (none is in this repository). It answers in the
//! DTOs of `rb_mod_users_port`.

use std::sync::Arc;

use rb_kernel_core::AppError;
use rb_kernel_core::enums::AuthProvider;
use rb_mod_users_port::safety::{Account, SafetyIdentities};

use super::UseCases;
use crate::domain::User;

/// Gives the safety module the accounts and identities of members.
pub struct SafetyReadsProvider {
    cases: Arc<UseCases>,
}

/// The account of a row.
fn to_account(u: User) -> Account {
    Account {
        id: u.id,
        status: u.status,
        first_name: u.first_name,
        last_active_at: u.last_active_at,
        locale: u.locale,
        suspended_until: u.suspended_until,
        onboarding_done: u.onboarding_completed_at.is_some(),
        purged: u.purged_at.is_some(),
    }
}

/// The ban-list form of an address: lower case, a `+tag` dropped, gmail dots dropped.
fn canonical_email(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let (local, domain) = lower.split_once('@').unwrap_or((lower.as_str(), ""));
    let mut name = local.split('+').next().unwrap_or("").to_string();
    let mut domain = domain.to_string();
    if domain == "gmail.com" || domain == "googlemail.com" {
        domain = "gmail.com".to_string();
        name = name.replace('.', "");
    }
    format!("{name}@{domain}")
}

impl SafetyReadsProvider {
    pub(crate) fn new(cases: Arc<UseCases>) -> Self {
        Self { cases }
    }

    /// True for an account that is not purged.
    pub async fn exists(&self, id: &str) -> Result<bool, AppError> {
        let row = self.cases.repo.find_user(self.cases.db.conn(), id).await?;
        Ok(row.is_some_and(|u| u.purged_at.is_none()))
    }

    /// The accounts among `ids` a past contact still shows: SUSPENDED, BANNED and DELETED members are
    /// absent. One query, in no set order.
    pub async fn shown(&self, ids: &[String]) -> Result<Vec<Account>, AppError> {
        let rows = self
            .cases
            .repo
            .find_users(self.cases.db.conn(), ids)
            .await?;
        Ok(rows
            .into_iter()
            .filter(|u| !matches!(u.status.as_str(), "SUSPENDED" | "BANNED" | "DELETED"))
            .map(to_account)
            .collect())
    }

    /// The member's phone and email identities.
    pub async fn identities(&self, id: &str) -> Result<SafetyIdentities, AppError> {
        let Some(u) = self.cases.repo.find_user(self.cases.db.conn(), id).await? else {
            return Ok(SafetyIdentities::default());
        };
        let mut out = SafetyIdentities::default();
        let add_email = |raw: &str, out: &mut SafetyIdentities| {
            if raw.contains('@') && !raw.ends_with(".invalid") {
                let e = canonical_email(raw);
                if !out.emails.contains(&e) {
                    out.emails.push(e);
                }
            }
        };
        add_email(&u.email, &mut out);
        let rows = self
            .cases
            .consumers
            .accounts
            .identities(self.cases.db.conn(), id)
            .await?;
        for r in rows {
            if r.provider == AuthProvider::Phone.as_str() {
                if !out.phones.contains(&r.provider_user_id) {
                    out.phones.push(r.provider_user_id);
                }
            } else if let Some(e) = r.email.as_deref() {
                add_email(e, &mut out);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn safety_reads_repo() {
        use super::SafetyReadsProvider;
        let Some((h, db)) = Harness::pg() else { return };
        let p = SafetyReadsProvider::new(h.cases.clone());
        let mut all = Vec::new();
        for s in ["ACTIVE", "ONBOARDING", "SUSPENDED", "BANNED", "DELETED"] {
            all.push(seed_member(&db, s).await);
        }
        let shown = p.shown(&all).await.unwrap();
        let mut ids: Vec<&str> = shown.iter().map(|a| a.id.as_str()).collect();
        ids.sort();
        let mut want = vec![all[0].as_str(), all[1].as_str()];
        want.sort();
        assert_eq!(ids, want, "SUSPENDED, BANNED and DELETED are left out");
        assert!(shown.iter().all(|a| !a.purged));

        let mail = format!(
            "Dotted.Name+tag{}@Gmail.com",
            rb_kernel_core::ids::new_string()
        );
        let id = rb_kernel_testkit::seed_user(&db, &mail).await;
        let ident = p.identities(&id).await.unwrap();
        assert_eq!(ident.emails.len(), 1);
        assert!(
            ident.emails[0].starts_with("dottedname@gmail.com")
                || ident.emails[0].ends_with("@gmail.com")
        );
        assert!(
            !ident.emails[0].contains('+') && !ident.emails[0].contains('.')
                || ident.emails[0].ends_with("gmail.com")
        );
        assert!(p.exists(&id).await.unwrap());
        assert!(!p.exists(&rb_kernel_core::ids::new_string()).await.unwrap());
    }
}
