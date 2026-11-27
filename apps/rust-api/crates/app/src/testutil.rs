//! Test helpers: configs from pairs and a log capture.

use std::io::Write;
use std::sync::{Arc, Mutex};

use rb_kernel_config::{Config, Vars};

/// A config from the defaults plus `pairs`; a refusal fails the test.
pub(crate) fn cfg(pairs: &[(&str, &str)]) -> Config {
    try_cfg(pairs).unwrap_or_else(|e| panic!("config refused: {e}"))
}

pub(crate) fn try_cfg(pairs: &[(&str, &str)]) -> Result<Config, rb_kernel_config::ConfigErrors> {
    Config::from_vars(&Vars::from_pairs(pairs.iter().copied()))
}

/// What production needs besides the drivers.
pub(crate) const PRODUCTION: &[(&str, &str)] = &[
    ("APP_ENV", "production"),
    ("AUTH_OTP_SECRET", "otp-secret-otp-secret-otp-secret"),
    ("APP_ENCRYPTION_KEY", "0123456789abcdef0123456789abcdef"),
    (
        "MARKETING_UNSUBSCRIBE_SECRET",
        "unsub-secret-unsub-secret-123",
    ),
    ("JWT_PRIVATE_KEY", "private"),
    ("JWT_PUBLIC_KEY", "public"),
    ("MATCHMAKING_TICKET_KEY", "ticket-key"),
    ("SMS_PROVIDER", "twilio"),
    ("SMTP_HOST", "smtp.example.com"),
];

/// Collects the log lines of a scope.
#[derive(Clone, Default)]
pub(crate) struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl LogBuf {
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for LogBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuf {
    type Writer = LogBuf;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// A subscriber at `level` writing to the returned buffer, for `with_default`.
pub(crate) fn capture(level: tracing::Level) -> (impl tracing::Subscriber + Send + Sync, LogBuf) {
    let buf = LogBuf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(level)
        .finish();
    (sub, buf)
}
