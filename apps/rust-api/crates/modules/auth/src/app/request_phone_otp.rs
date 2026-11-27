use rb_kernel_core::AppError;
use rb_kernel_core::enums::Locale;
use rb_mod_auth_port::{OtpChallenge, ParsedPhone};

use super::UseCases;
use super::otp::{
    DAY, HOUR, OTP_RESEND_COOLDOWN, OtpLimit, SMS_COUNTRY_DAILY_CAP, SMS_IP_DAILY_CAP,
    SMS_IP_HOURLY_CAP, SMS_NUMBER_DAILY_CAP, SMS_PREFIX_DAILY_CAP, SMS_PREFIX_HOURLY_CAP, hashed,
    seconds,
};
use super::request_email_otp::otp_locale;
use crate::domain::otp_rate_limited;

/// Half a cap, rounded up: where `sms_spike` alerts.
fn half(n: u32) -> u32 {
    n.div_ceil(2)
}

impl UseCases {
    /// Texts a sign-in code to a parsed number: the SMS-pumping caps per client
    /// address, number, number prefix and country.
    pub async fn request_phone_otp(
        &self,
        p: &ParsedPhone,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError> {
        let ip_hash = hashed(ip);
        let limits = [
            OtpLimit::new(format!("sms-ip-h:{ip_hash}"), SMS_IP_HOURLY_CAP, HOUR),
            OtpLimit::new(format!("sms-ip-d:{ip_hash}"), SMS_IP_DAILY_CAP, DAY),
            OtpLimit::new(
                format!("sms-num:{}", hashed(&p.e164)),
                SMS_NUMBER_DAILY_CAP,
                DAY,
            ),
            OtpLimit::new(
                format!("sms-pre-h:{}", p.prefix),
                SMS_PREFIX_HOURLY_CAP,
                HOUR,
            )
            .alert(
                half(SMS_PREFIX_HOURLY_CAP),
                format!("prefix={} hour", p.prefix),
            ),
            OtpLimit::new(format!("sms-pre-d:{}", p.prefix), SMS_PREFIX_DAILY_CAP, DAY).alert(
                half(SMS_PREFIX_DAILY_CAP),
                format!("prefix={} day", p.prefix),
            ),
            OtpLimit::new(format!("sms-cc:{}", p.country), SMS_COUNTRY_DAILY_CAP, DAY).alert(
                half(SMS_COUNTRY_DAILY_CAP),
                format!("country={} day", p.country),
            ),
        ];
        let vi = otp_locale(locale) == Locale::Vi;
        self.issue_otp(&p.e164, &limits, |_, code| async move {
            let body = if vi {
                format!("{code} là mã Boilerplate của bạn. Mã có hiệu lực trong 10 phút.")
            } else {
                format!("{code} is your Boilerplate code. It expires in 10 minutes.")
            };
            if let Err(e) = self.sms.send(&p.e164, &body).await {
                tracing::error!(country = %p.country, error = %e, "sms_failed");
                return Err(otp_rate_limited()
                    .with_extra("retryAfterSeconds", seconds(OTP_RESEND_COOLDOWN)));
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use rb_kernel_core::enums::Locale;
    use rb_mod_auth_port::ParsedPhone;
    use std::sync::atomic::Ordering;

    fn phone(e164: &str) -> ParsedPhone {
        ParsedPhone {
            e164: e164.into(),
            prefix: "8490".into(),
            country: "VN".into(),
        }
    }

    #[tokio::test]
    async fn request_phone_otp_rules() {
        let h = Harness::new();
        let c = &h.cases;
        c.request_phone_otp(&phone("+84900000001"), Locale::En, "1.1.1.1")
            .await
            .unwrap();
        c.request_phone_otp(&phone("+84900000002"), Locale::Vi, "1.1.1.1")
            .await
            .unwrap();
        let sent = h.sms.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert!(
            sent[0]
                .1
                .ends_with("is your Boilerplate code. It expires in 10 minutes.")
        );
        assert!(sent[1].1.contains("là mã Boilerplate của bạn"));
        // six caps: per number per day is 5, but the cooldown stops a repeat first, so the ip
        // hourly cap (10) is the one reached by distinct numbers from one address
        for i in 3..=10 {
            c.request_phone_otp(&phone(&format!("+8490000{i:04}")), Locale::En, "1.1.1.1")
                .await
                .unwrap();
        }
        let e = c
            .request_phone_otp(&phone("+84900009999"), Locale::En, "1.1.1.1")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "RATE_LIMITED");
        // a provider failure is RATE_LIMITED with the cooldown as retry
        h.sms.fail.store(true, Ordering::SeqCst);
        let e = c
            .request_phone_otp(&phone("+84900008888"), Locale::En, "3.3.3.3")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "RATE_LIMITED");
        assert!(format!("{:?}", e.extra()).contains("60"));
    }
}
