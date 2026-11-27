use crate::{BoxFuture, MailError, Mailer, Message};

/// Writes the mail to the log; used when no SMTP host is configured (dev only).
#[derive(Debug, Default, Clone)]
pub struct LogMailer;

impl Mailer for LogMailer {
    fn send<'a>(&'a self, message: &'a Message) -> BoxFuture<'a, Result<(), MailError>> {
        Box::pin(async move {
            tracing::info!(
                to = ?message.to,
                subject = %message.subject,
                text = %message.text,
                "mail (log driver)"
            );
            Ok(())
        })
    }
}
