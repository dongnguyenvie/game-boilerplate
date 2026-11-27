use std::time::Duration;

use rb_infra_mailer::{Data, MailError};
use rb_infra_queue::{EnqueueOptions, HandlerOptions, JobError, JobResult, QueueExt};
use rb_infra_security::Cipher;
use rb_kernel_core::AppError;

use super::UseCases;
use super::otp::{OTP_TTL, mail_code_key};
use crate::domain::jobs::{OTP_MAIL, OtpMailPayload};

/// The retries of `auth.otp-mail`: 5 attempts 2 s apart, doubling (about 30 s in all), each
/// bounded to 30 s, so a code reaches the member well inside its 10 minutes.
pub(crate) fn otp_mail_options() -> HandlerOptions {
    HandlerOptions::default()
        .attempts(5)
        .backoff(Duration::from_secs(2))
        .timeout(Duration::from_secs(30))
}

impl UseCases {
    /// Enqueues `auth.otp-mail` for one challenge; a second enqueue for the same challenge while
    /// the first waits is a no-op.
    pub async fn enqueue_otp_mail(&self, payload: &OtpMailPayload) -> Result<String, AppError> {
        self.jobs
            .enqueue_json(
                OTP_MAIL,
                payload,
                EnqueueOptions::new().dedupe_id(format!("auth:otp-mail:{}", payload.challenge_id)),
            )
            .await
            .map_err(AppError::internal)
    }

    /// The run of `auth.otp-mail`: renders `otp-code` for the challenge's address and sends it. A
    /// challenge that expired, was used or was replaced sends nothing; a transport failure is
    /// retried, a template failure is not. The code leaves the cache once mailed.
    pub async fn run_otp_mail(&self, payload: OtpMailPayload) -> JobResult {
        let key = mail_code_key(&payload.challenge_id);
        let code = self
            .cache
            .get(&key)
            .await
            .map_err(|e| JobError::retry(e.to_string()))?;
        let to = self
            .open_challenge_subject(&payload.challenge_id)
            .await
            .map_err(|e| JobError::retry(e.to_string()))?;
        let (Some(sealed), Some(to)) = (code, to) else {
            tracing::info!(challenge = %payload.challenge_id, "otp mail: challenge gone, nothing to send");
            return Ok(());
        };
        // A code sealed under another AUTH_OTP_SECRET can never be opened: no retry.
        let code = self
            .otp_mail_cipher()
            .map_err(|e| JobError::permanent(e.to_string()))?
            .decrypt(&String::from_utf8_lossy(&sealed))
            .map_err(|e| JobError::permanent(format!("otp mail: {e}")))?;
        let mut data = Data::new();
        data.insert("code".into(), code.into());
        data.insert("expiresInMinutes".into(), (OTP_TTL.as_secs() / 60).into());
        data.insert("locale".into(), payload.locale.as_str().into());
        self.mail
            .send("otp-code", &to, &data)
            .await
            .map_err(|e| match e {
                MailError::Send(_) => JobError::retry(e.to_string()),
                other => JobError::permanent(other.to_string()),
            })?;
        if let Err(e) = self.cache.delete(&[key.as_str()]).await {
            tracing::warn!(error = %e, "otp mail: code not cleared, it expires with the challenge");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use rb_infra_cache::Cache;
    use rb_infra_queue::JobError;
    use rb_kernel_core::enums::Locale;

    use super::mail_code_key;
    use crate::app::testing::Harness;
    use crate::domain::jobs::{OTP_MAIL, OtpMailPayload};

    /// The request answers once the job is queued, so a mail server that is down never
    /// fails sign-in; the job retries the send and the code still arrives afterwards.
    #[tokio::test]
    async fn smtp_outage_does_not_fail_the_request() {
        let h = Harness::queued();
        h.mail.fail.store(true, Ordering::SeqCst);
        let ch = h
            .cases
            .request_email_otp("down@x.io", Locale::Vi, "1.1.1.1")
            .await
            .expect("the request does not wait on SMTP");
        let jobs = h.jobs.taken(OTP_MAIL);
        assert_eq!(jobs.len(), 1);
        let payload: OtpMailPayload = serde_json::from_value(jobs[0].clone()).unwrap();
        assert_eq!(payload.challenge_id, ch.challenge_id);
        assert_eq!(payload.locale, Locale::Vi);
        // neither the address nor the code is in the job store
        let raw = jobs[0].to_string();
        assert!(!raw.contains("down@x.io"), "{raw}");
        // the cache holds the code sealed, never in the clear
        let sealed = h
            .cache
            .get(&mail_code_key(&ch.challenge_id))
            .await
            .unwrap()
            .unwrap();
        let sealed = String::from_utf8_lossy(&sealed).into_owned();
        assert!(!sealed.chars().all(|c| c.is_ascii_digit()), "{sealed}");

        // SMTP down: a retryable failure, nothing sent, the code kept for the retry
        let e = h.cases.run_otp_mail(payload.clone()).await.unwrap_err();
        assert!(matches!(e, JobError::Retry(_)), "{e:?}");
        assert!(h.mail.to("down@x.io").is_empty());
        // SMTP back: the retry mails the code, which then leaves the cache
        h.mail.fail.store(false, Ordering::SeqCst);
        h.cases.run_otp_mail(payload.clone()).await.unwrap();
        let code = h.mailed_code("down@x.io");
        assert_eq!(code.len(), 6);
        assert!(
            !sealed.contains(&code) && !raw.contains(&code),
            "{sealed} {raw}"
        );
        assert!(h.mail.to("down@x.io")[0].text.contains("locale=vi"));
        assert!(
            h.cache
                .get(&mail_code_key(&ch.challenge_id))
                .await
                .unwrap()
                .is_none()
        );
        // a duplicate delivery after success sends nothing more (at least once)
        h.cases.run_otp_mail(payload).await.unwrap();
        assert_eq!(h.mail.to("down@x.io").len(), 1);
    }

    /// A job that runs after its challenge was replaced sends nothing: the member only
    /// ever gets the code that works.
    #[tokio::test]
    async fn a_replaced_challenge_mails_nothing() {
        let h = Harness::queued();
        h.cases
            .request_email_otp("again@x.io", Locale::En, "1.1.1.1")
            .await
            .unwrap();
        h.clear_cooldown("again@x.io").await;
        h.cases
            .request_email_otp("again@x.io", Locale::En, "1.1.1.1")
            .await
            .unwrap();
        let jobs = h.jobs.taken(OTP_MAIL);
        assert_eq!(jobs.len(), 2);
        for j in &jobs {
            let p: OtpMailPayload = serde_json::from_value(j.clone()).unwrap();
            h.cases.run_otp_mail(p).await.unwrap();
        }
        assert_eq!(h.mail.to("again@x.io").len(), 1, "only the open challenge");
    }

    /// A template that cannot render is not retried.
    #[tokio::test]
    async fn a_template_failure_is_permanent() {
        let h = Harness::queued_without_templates();
        h.cases
            .request_email_otp("t@x.io", Locale::En, "1.1.1.1")
            .await
            .unwrap();
        let p: OtpMailPayload = serde_json::from_value(h.jobs.taken(OTP_MAIL)[0].clone()).unwrap();
        let e = h.cases.run_otp_mail(p).await.unwrap_err();
        assert!(e.is_permanent(), "{e:?}");
    }
}
