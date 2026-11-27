use rb_infra_security::Cipher;
use rb_kernel_core::enums::Locale;
use rb_kernel_core::{AppError, validate};
use rb_mod_auth_port::OtpChallenge;

use super::UseCases;
use super::otp::{
    DAY, HOUR, OTP_PER_EMAIL_PER_DAY, OTP_PER_IP_PER_HOUR, OTP_TTL, OtpLimit, hashed, mail_code_key,
};
use crate::domain::invalid_email;
use crate::domain::jobs::OtpMailPayload;

/// The locale of a code message: Vietnamese or English.
pub(crate) fn otp_locale(l: Locale) -> Locale {
    if l == Locale::Vi {
        Locale::Vi
    } else {
        Locale::En
    }
}

impl UseCases {
    /// Mails a sign-in code: 30 per client address and hour, 10 per address and day,
    /// then the job `auth.otp-mail` sends the template `otp-code`: the request never
    /// waits on SMTP, and a mail server that is down delays the code instead of failing sign-in.
    pub async fn request_email_otp(
        &self,
        raw_email: &str,
        locale: Locale,
        ip: &str,
    ) -> Result<OtpChallenge, AppError> {
        let email = validate::normalize_email(raw_email);
        if !validate::email(&email) {
            return Err(invalid_email());
        }
        let limits = [
            OtpLimit::new(format!("otp-ip:{}", hashed(ip)), OTP_PER_IP_PER_HOUR, HOUR),
            OtpLimit::new(
                format!("otp-email:{}", hashed(&email)),
                OTP_PER_EMAIL_PER_DAY,
                DAY,
            ),
        ];
        let locale = otp_locale(locale);
        self.issue_otp(&email, &limits, |id, code| async move {
            let sealed = self
                .otp_mail_cipher()?
                .encrypt(&code)
                .map_err(AppError::internal)?;
            self.cache
                .set(&mail_code_key(&id), sealed.as_bytes(), OTP_TTL)
                .await
                .map_err(AppError::internal)?;
            self.enqueue_otp_mail(&OtpMailPayload {
                challenge_id: id,
                locale,
            })
            .await
            .map(|_| ())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::app::testing::Harness;
    use rb_kernel_core::enums::Locale;

    #[tokio::test]
    async fn request_email_otp_rules() {
        let h = Harness::new();
        let c = &h.cases;
        assert_eq!(
            c.request_email_otp("nope", Locale::En, "1.1.1.1")
                .await
                .unwrap_err()
                .code(),
            "INVALID_EMAIL"
        );
        c.request_email_otp(" A@X.io ", Locale::Vi, "1.1.1.1")
            .await
            .unwrap();
        let sent = h.mail.to("a@x.io");
        assert_eq!(sent.len(), 1);
        assert!(sent[0].text.contains("minutes=10"));
        assert!(sent[0].text.contains("locale=vi"));
        assert_eq!(sent[0].subject, "subject vi");
        let code = sent[0]
            .text
            .split("code=")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        assert_eq!(code.len(), 6);
        // an unknown locale falls back to EN
        c.request_email_otp("b@x.io", Locale::En, "1.1.1.1")
            .await
            .unwrap();
        assert!(h.mail.to("b@x.io")[0].text.contains("locale=en"));
        // 30 per client address and hour (otp-ip): the 29 left pass, the 31st is limited
        for i in 0..28 {
            c.request_email_otp(&format!("u{i}@x.io"), Locale::En, "1.1.1.1")
                .await
                .unwrap();
        }
        let e = c
            .request_email_otp("z@x.io", Locale::En, "1.1.1.1")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "RATE_LIMITED");
        // another address is not limited; the same email waits the cooldown
        c.request_email_otp("z@x.io", Locale::En, "2.2.2.2")
            .await
            .unwrap();
        assert_eq!(
            c.request_email_otp("z@x.io", Locale::En, "2.2.2.2")
                .await
                .unwrap_err()
                .code(),
            "OTP_COOLDOWN"
        );
    }
}
