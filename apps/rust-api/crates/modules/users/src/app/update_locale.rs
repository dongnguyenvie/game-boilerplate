use rb_kernel_core::AppError;
use rb_kernel_core::enums::Locale;

use super::{Me, UseCases};

impl UseCases {
    /// Sets the UI and email language and returns the account.
    pub async fn update_locale(&self, user_id: &str, locale: Locale) -> Result<Me, AppError> {
        self.own_row(user_id).await?;
        let now = self.clock.now();
        self.repo
            .set_locale(self.db.conn(), user_id, locale.as_str(), now)
            .await?;
        self.me(user_id).await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    use rb_kernel_core::Clock;
    use rb_kernel_core::enums::Locale;
    #[tokio::test]
    async fn update_locale_rules() {
        let h = Harness::with_user("u1");
        let me = h.cases.update_locale("u1", Locale::Vi).await.unwrap();
        assert_eq!(me.locale, "vi");
        assert_eq!(h.repo.get("u1").locale, "vi");
        assert_eq!(h.repo.get("u1").updated_at, h.clock.now());
        assert_eq!(
            h.cases
                .update_locale("nobody", Locale::En)
                .await
                .unwrap_err()
                .status(),
            404
        );
    }
}
