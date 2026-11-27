use crate::{BoxFuture, Sender, SmsError};

/// Twilio settings (`TWILIO_*`).
#[derive(Debug, Clone)]
pub struct TwilioOptions {
    pub account_sid: String,
    pub auth_token: String,
    /// Sender number or messaging service, E.164.
    pub from: String,
}

/// Twilio Messages API over reqwest.
pub struct TwilioSender {
    client: reqwest::Client,
    options: TwilioOptions,
}

impl TwilioSender {
    pub fn new(options: TwilioOptions) -> Self {
        Self {
            client: reqwest::Client::new(),
            options,
        }
    }

    /// Builds the request without sending it.
    pub fn build(&self, to: &str, body: &str) -> Result<reqwest::Request, SmsError> {
        let url = format!(
            "https://api.twilio.com/2010-04-01/Accounts/{}/Messages.json",
            self.options.account_sid
        );
        self.client
            .post(url)
            .basic_auth(&self.options.account_sid, Some(&self.options.auth_token))
            .form(&[
                ("To", to),
                ("From", self.options.from.as_str()),
                ("Body", body),
            ])
            .build()
            .map_err(|e| SmsError::Send(e.to_string()))
    }
}

impl Sender for TwilioSender {
    fn send<'a>(&'a self, to: &'a str, body: &'a str) -> BoxFuture<'a, Result<(), SmsError>> {
        Box::pin(async move {
            let request = self.build(to, body)?;
            let response = self
                .client
                .execute(request)
                .await
                .map_err(|e| SmsError::Send(e.to_string()))?;
            let status = response.status();
            if !status.is_success() {
                return Err(SmsError::Send(format!("twilio status {status}")));
            }
            Ok(())
        })
    }
}
