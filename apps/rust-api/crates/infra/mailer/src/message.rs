use std::collections::BTreeMap;

/// One email. An empty `from` uses the mailer's default sender (`MAIL_FROM`).
#[derive(Debug, Clone, Default)]
pub struct Message {
    pub from: String,
    pub to: Vec<String>,
    pub reply_to: String,
    pub subject: String,
    pub html: String,
    pub text: String,
    pub headers: BTreeMap<String, String>,
}
