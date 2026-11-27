use rb_kernel_core::enums::Locale;

use super::UseCases;

impl UseCases {
    /// Texts the old number that the account moved to another one: only the last 2 digits
    /// of the new number; a failure is logged.
    pub async fn send_phone_changed_notice(
        &self,
        previous_e164: &str,
        new_e164: &str,
        locale: Locale,
    ) {
        let tail = &new_e164[new_e164.len().saturating_sub(2)..];
        let body = if locale == Locale::Vi {
            format!(
                "Số điện thoại của tài khoản Boilerplate đã được đổi sang số kết thúc bằng {tail}. Nếu không phải bạn, hãy liên hệ hỗ trợ."
            )
        } else {
            format!(
                "Your Boilerplate account phone number was changed to one ending in {tail}. If this wasn't you, contact support."
            )
        };
        if let Err(e) = self.sms.send(previous_e164, &body).await {
            tracing::warn!(error = %e, "sms_change_notice_failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use rb_kernel_core::enums::Locale;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn notice_body() {
        let h = Harness::new();
        h.cases
            .send_phone_changed_notice("+84900000001", "+84900000042", Locale::En)
            .await;
        h.cases
            .send_phone_changed_notice("+84900000001", "+84900000042", Locale::Vi)
            .await;
        let sent = h.sms.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].0, "+84900000001");
        assert!(sent[0].1.contains("ending in 42."));
        assert!(!sent[0].1.contains("0042"));
        assert!(sent[1].1.contains("kết thúc bằng 42."));
        // a failure only logs
        h.sms.fail.store(true, Ordering::SeqCst);
        h.cases
            .send_phone_changed_notice("+84900000001", "+84900000042", Locale::En)
            .await;
        assert_eq!(h.sms.sent.lock().unwrap().len(), 2);
    }
}
