use rb_kernel_core::AppError;
use rb_kernel_core::enums::MemberStatus;

use super::{MemberRow, UseCases};
use crate::domain::not_found;

impl UseCases {
    /// One member by id, as the directory shows them; NOT_FOUND for a member that is not
    /// ACTIVE.
    pub async fn member(&self, member_id: &str) -> Result<MemberRow, AppError> {
        let m = match self.repo.find_user(self.db.conn(), member_id).await? {
            Some(m) if m.status == MemberStatus::Active.as_str() => m,
            _ => return Err(not_found()),
        };
        Ok(m.into())
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn member_rules() {
        let h = Harness::with_user("m1");
        let row = h.cases.member("m1").await.unwrap();
        assert_eq!((row.id.as_str(), row.name.as_str()), ("m1", "Lan"));
        for status in ["SUSPENDED", "BANNED", "DELETED", "ONBOARDING"] {
            let mut u = user(&format!("s-{status}"));
            u.status = status.into();
            h.repo.put(u);
            let e = h.cases.member(&format!("s-{status}")).await.unwrap_err();
            assert_eq!(e.status(), 404, "{status}");
        }
        assert_eq!(h.cases.member("nope").await.unwrap_err().status(), 404);
    }
}
