//! `rb_infra_sms`: SMS sender trait for phone sign-in with a twilio driver, a stub (log) driver and
//! the email-sandbox driver, each behind a cargo feature. Nothing is sent by building
//! a request.

#[cfg(feature = "email-sandbox")]
mod email;
#[cfg(feature = "stub")]
mod stub;
#[cfg(feature = "twilio")]
mod twilio;

use std::future::Future;
use std::pin::Pin;

#[cfg(feature = "email-sandbox")]
pub use email::{EmailSandboxSender, allowed_smtp_host};
#[cfg(feature = "stub")]
pub use stub::StubSender;
#[cfg(feature = "twilio")]
pub use twilio::{TwilioOptions, TwilioSender};

/// Boxed future returned by the object-safe async traits of the infra crates.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors of the SMS component.
#[derive(Debug, thiserror::Error)]
pub enum SmsError {
    /// The provider refused or the call failed.
    #[error("sms send: {0}")]
    Send(String),
    /// The driver is refused by the environment.
    #[error("sms driver `{0}` is refused in production")]
    RefusedInProduction(&'static str),
    /// The SMTP host of the email sandbox is not a catch-all.
    #[error("sms email sandbox needs a catch-all SMTP host, got `{0}`")]
    SandboxHost(String),
}

/// Sends one SMS to an E.164 number.
pub trait Sender: Send + Sync {
    fn send<'a>(&'a self, to: &'a str, body: &'a str) -> BoxFuture<'a, Result<(), SmsError>>;
}

/// `stub` and `email` are demo drivers; production refuses them.
pub fn ensure_allowed(provider: &'static str, production: bool) -> Result<(), SmsError> {
    if production && matches!(provider, "stub" | "email") {
        return Err(SmsError::RefusedInProduction(provider));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn production_refuses_demo_drivers() {
        assert!(matches!(
            ensure_allowed("stub", true),
            Err(SmsError::RefusedInProduction("stub"))
        ));
        assert!(matches!(
            ensure_allowed("email", true),
            Err(SmsError::RefusedInProduction("email"))
        ));
        assert!(ensure_allowed("twilio", true).is_ok());
        assert!(ensure_allowed("stub", false).is_ok());
        assert!(ensure_allowed("email", false).is_ok());
    }

    #[cfg(feature = "email-sandbox")]
    mod sandbox {
        use std::sync::{Arc, Mutex};

        use rb_infra_mailer::{BoxFuture, MailError, Mailer, Message};

        use super::*;

        #[derive(Default)]
        struct Capture(Mutex<Vec<Message>>);
        impl Mailer for Capture {
            fn send<'a>(&'a self, m: &'a Message) -> BoxFuture<'a, Result<(), MailError>> {
                self.0.lock().unwrap().push(m.clone());
                Box::pin(async { Ok(()) })
            }
        }

        struct Failing;
        impl Mailer for Failing {
            fn send<'a>(&'a self, _: &'a Message) -> BoxFuture<'a, Result<(), MailError>> {
                Box::pin(async { Err(MailError::Send("down".into())) })
            }
        }

        #[test]
        fn sandbox_address() {
            let m: Arc<dyn Mailer> = Arc::new(Capture::default());
            let s = EmailSandboxSender::new(m.clone(), "");
            assert_eq!(s.address("+84901234567"), "84901234567@phone.test");
            assert_eq!(s.address("84901234567"), "84901234567@phone.test");
            let s = EmailSandboxSender::new(m, "sms.example");
            assert_eq!(s.address("+1555"), "1555@sms.example");
        }

        #[tokio::test]
        async fn sandbox_mails_the_sms() {
            let cap = Arc::new(Capture::default());
            let s = EmailSandboxSender::new(cap.clone(), "");
            s.send("+84901234567", "code 123456").await.unwrap();
            {
                let sent = cap.0.lock().unwrap();
                assert_eq!(sent.len(), 1);
                assert_eq!(sent[0].to, vec!["84901234567@phone.test"]);
                assert_eq!(sent[0].text, "code 123456");
                assert_eq!(sent[0].subject, "SMS to +84901234567");
            }
            let bad = EmailSandboxSender::new(Arc::new(Failing), "");
            assert!(matches!(bad.send("+1", "x").await, Err(SmsError::Send(_))));
        }

        #[test]
        fn catch_all_hosts() {
            for h in [
                "localhost",
                "127.0.0.1",
                "Mailpit",
                "mailhog.local",
                "my-mailpit-host",
            ] {
                assert!(allowed_smtp_host(h), "{h}");
            }
            for h in [
                "smtp.sendgrid.net",
                "email-smtp.us-east-1.amazonaws.com",
                "",
            ] {
                assert!(!allowed_smtp_host(h), "{h}");
            }
        }
    }

    #[cfg(feature = "stub")]
    #[tokio::test]
    async fn stub_sends_nothing_and_succeeds() {
        assert!(StubSender.send("+1", "x").await.is_ok());
    }

    #[cfg(feature = "twilio")]
    mod twilio {
        use base64::Engine as _;

        use super::*;

        fn sender() -> TwilioSender {
            TwilioSender::new(TwilioOptions {
                account_sid: "AC123".into(),
                auth_token: "tok".into(),
                from: "+15005550006".into(),
            })
        }

        #[test]
        fn twilio_builds_request() {
            let r = sender().build("+84901234567", "code & más").unwrap();
            assert_eq!(r.method(), "POST");
            assert_eq!(
                r.url().as_str(),
                "https://api.twilio.com/2010-04-01/Accounts/AC123/Messages.json"
            );
            let auth = r.headers()["authorization"].to_str().unwrap();
            let want = format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode("AC123:tok")
            );
            assert_eq!(auth, want);
            assert_eq!(
                r.headers()["content-type"],
                "application/x-www-form-urlencoded"
            );
            let body = std::str::from_utf8(r.body().unwrap().as_bytes().unwrap()).unwrap();
            let pairs: Vec<(String, String)> = body
                .split('&')
                .map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap();
                    (k.to_owned(), v.to_owned())
                })
                .collect();
            assert_eq!(pairs[0], ("To".into(), "%2B84901234567".into()));
            assert_eq!(pairs[1], ("From".into(), "%2B15005550006".into()));
            assert_eq!(pairs[2].0, "Body");
            assert!(pairs[2].1.starts_with("code+%26+m"), "{}", pairs[2].1);
        }
    }
}
