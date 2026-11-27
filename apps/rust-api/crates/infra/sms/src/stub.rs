use crate::{BoxFuture, Sender, SmsError};

/// Writes each SMS to the log (dev only).
#[derive(Debug, Default, Clone)]
pub struct StubSender;

impl Sender for StubSender {
    fn send<'a>(&'a self, to: &'a str, body: &'a str) -> BoxFuture<'a, Result<(), SmsError>> {
        Box::pin(async move {
            tracing::info!(%to, %body, "sms (stub driver)");
            Ok(())
        })
    }
}
