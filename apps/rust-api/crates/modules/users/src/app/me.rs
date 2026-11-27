use chrono::{DateTime, Utc};
use rb_kernel_core::AppError;
use rb_kernel_core::enums::MemberStatus;

use super::UseCases;
use crate::domain::{OnboardingStatus, User, contact_email, not_found, onboarding_status};

/// The signed-in member's own account.
#[derive(Debug, Clone, PartialEq)]
pub struct Me {
    pub id: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub status: String,
    pub first_name: Option<String>,
    pub time_zone: String,
    pub locale: String,
    pub onboarding_completed_at: Option<DateTime<Utc>>,
    pub onboarding: OnboardingStatus,
}

impl Me {
    pub(super) fn of(u: &User) -> Self {
        Self {
            id: u.id.clone(),
            email: contact_email(u).map(str::to_owned),
            phone: u.phone.clone(),
            status: u.status.clone(),
            first_name: u.first_name.clone(),
            time_zone: u.time_zone.clone(),
            locale: u.locale.clone(),
            onboarding_completed_at: u.onboarding_completed_at,
            onboarding: onboarding_status(u),
        }
    }
}

impl UseCases {
    /// The member with its onboarding status.
    pub async fn me(&self, user_id: &str) -> Result<Me, AppError> {
        Ok(Me::of(&self.own_row(user_id).await?))
    }

    /// The caller's own row; a deleted or purged account answers NOT_FOUND.
    pub(super) async fn own_row(&self, user_id: &str) -> Result<User, AppError> {
        match self.repo.find_user(self.db.conn(), user_id).await? {
            Some(u) if u.status != MemberStatus::Deleted.as_str() => Ok(u),
            _ => Err(not_found()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn me_rules() {
        let h = Harness::new();
        let mut a = user("a1");
        a.email = "x@phone.invalid".into();
        a.phone = Some("+84912345678".into());
        h.repo.put(a);
        let me = h.cases.me("a1").await.unwrap();
        assert_eq!(me.email, None, "a placeholder email is hidden");
        assert_eq!(me.phone.as_deref(), Some("+84912345678"));
        h.repo.put(user("b1"));
        assert_eq!(
            h.cases.me("b1").await.unwrap().email.as_deref(),
            Some("b1@example.test")
        );
        let mut d = user("d1");
        d.status = "DELETED".into();
        h.repo.put(d);
        assert_eq!(h.cases.me("d1").await.unwrap_err().status(), 404);
        assert_eq!(h.cases.me("unknown").await.unwrap_err().status(), 404);
    }
}
