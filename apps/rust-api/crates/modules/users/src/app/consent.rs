use rb_kernel_core::{AppError, codes};

use super::UseCases;

impl UseCases {
    /// The consent guard of member operations: 403 `CONSENT_REQUIRED` unless the member
    /// accepted the current Terms and Privacy.
    pub async fn require_consent(&self, user_id: &str) -> Result<(), AppError> {
        if self.consumers.consent.has_current_consent(user_id).await? {
            Ok(())
        } else {
            Err(AppError::forbidden(
                codes::CONSENT_REQUIRED,
                "consent required",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::*;
    #[tokio::test]
    async fn require_consent_rules() {
        let h = Harness::new();
        h.cases.require_consent("u1").await.unwrap();
        h.consent
            .0
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let e = h.cases.require_consent("u1").await.unwrap_err();
        assert_eq!(
            (e.status(), e.code()),
            (403, rb_kernel_core::codes::CONSENT_REQUIRED)
        );
    }
}
