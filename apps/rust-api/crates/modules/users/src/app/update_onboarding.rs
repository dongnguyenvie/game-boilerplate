use rb_kernel_core::AppError;

use super::{Me, UseCases};
use crate::domain::clean_first_name;

impl UseCases {
    /// Saves the first name (also how it is edited later) and returns the account; a
    /// missing name leaves it as it is.
    pub async fn update_onboarding(
        &self,
        user_id: &str,
        first_name: Option<&str>,
    ) -> Result<Me, AppError> {
        self.own_row(user_id).await?;
        if let Some(raw) = first_name {
            let name = clean_first_name(raw)?;
            let now = self.clock.now();
            self.repo
                .set_first_name(self.db.conn(), user_id, &name, now)
                .await?;
        }
        self.me(user_id).await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn update_onboarding_rules() {
        let h = Harness::with_user("u1");
        let me = h
            .cases
            .update_onboarding("u1", Some("  Minh   Anh "))
            .await
            .unwrap();
        assert_eq!(
            me.first_name.as_deref(),
            Some("Minh Anh"),
            "trimmed and collapsed"
        );
        assert_eq!(h.repo.get("u1").first_name.as_deref(), Some("Minh Anh"));
        for bad in ["", "   ", "<b>", &"a".repeat(200)] {
            let e = h
                .cases
                .update_onboarding("u1", Some(bad))
                .await
                .unwrap_err();
            assert_eq!(
                e.code(),
                rb_kernel_core::codes::INVALID_FIRST_NAME,
                "{bad:?}"
            );
        }
        assert_eq!(h.repo.get("u1").first_name.as_deref(), Some("Minh Anh"));
        let me = h.cases.update_onboarding("u1", None).await.unwrap();
        assert_eq!(me.first_name.as_deref(), Some("Minh Anh"));
        assert_eq!(
            h.cases
                .update_onboarding("zz", Some("Lan"))
                .await
                .unwrap_err()
                .status(),
            404
        );
    }
}
