use std::sync::Arc;

use rb_infra_mailer::{Mailer, Message};

use crate::{BoxFuture, Sender, SmsError};

/// The SMS demo sandbox: each SMS is mailed to `<E.164 digits>@<domain>` for a catch-all inbox such
/// as Mailpit.
pub struct EmailSandboxSender {
    mailer: Arc<dyn Mailer>,
    domain: String,
}

impl EmailSandboxSender {
    /// An empty `domain` means `phone.test`.
    pub fn new(mailer: Arc<dyn Mailer>, domain: &str) -> Self {
        let domain = if domain.is_empty() {
            "phone.test"
        } else {
            domain
        };
        Self {
            mailer,
            domain: domain.to_owned(),
        }
    }

    /// The inbox of a phone number: `+84901234567` -> `84901234567@<domain>`.
    pub fn address(&self, to: &str) -> String {
        format!("{}@{}", to.trim_start_matches('+'), self.domain)
    }
}

impl Sender for EmailSandboxSender {
    fn send<'a>(&'a self, to: &'a str, body: &'a str) -> BoxFuture<'a, Result<(), SmsError>> {
        Box::pin(async move {
            let message = Message {
                to: vec![self.address(to)],
                subject: format!("SMS to {to}"),
                text: body.to_owned(),
                ..Message::default()
            };
            self.mailer
                .send(&message)
                .await
                .map_err(|e| SmsError::Send(e.to_string()))
        })
    }
}

/// Whether the SMTP host is a catch-all (localhost, 127.0.0.1, a mailpit / mailhog host).
pub fn allowed_smtp_host(host: &str) -> bool {
    let h = host.to_lowercase();
    h == "localhost" || h == "127.0.0.1" || h.contains("mailpit") || h.contains("mailhog")
}
