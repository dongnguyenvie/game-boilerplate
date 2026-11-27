use lettre::message::header::{ContentType, HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message as LettreMessage, Tokio1Executor};

use crate::{BoxFuture, MailError, Mailer, Message};

/// The `SMTP_*` settings.
#[derive(Debug, Clone)]
pub struct SmtpOptions {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// Implicit TLS (port 465); otherwise plain, with STARTTLS when offered.
    pub secure: bool,
    /// Default sender (`MAIL_FROM`).
    pub from: String,
}

/// SMTP mailer: Mailpit in dev, SES / Resend / Postmark SMTP in production.
pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: String,
}

impl SmtpMailer {
    /// Builds the transport; nothing is dialled until `send`.
    pub fn new(o: &SmtpOptions) -> Result<Self, MailError> {
        let builder = if o.secure {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&o.host)
                .map_err(|e| MailError::Build(format!("smtp: {e}")))?
        } else {
            // Plain SMTP, upgraded to STARTTLS only when the server offers it
            // (Mailpit in dev offers none).
            let tls = match TlsParameters::new(o.host.clone()) {
                Ok(p) => Tls::Opportunistic(p),
                Err(_) => Tls::None,
            };
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&o.host).tls(tls)
        }
        .port(o.port);
        let builder = if o.user.is_empty() {
            builder
        } else {
            builder.credentials(Credentials::new(o.user.clone(), o.password.clone()))
        };
        Ok(Self {
            transport: builder.build(),
            from: o.from.clone(),
        })
    }

    /// Builds the wire message without sending it.
    pub fn build(&self, m: &Message) -> Result<LettreMessage, MailError> {
        let parse = |what: &str, v: &str| {
            v.parse::<Mailbox>()
                .map_err(|e| MailError::Build(format!("{what}: {e}")))
        };
        let from = if m.from.is_empty() {
            &self.from
        } else {
            &m.from
        };
        let mut b = LettreMessage::builder()
            .from(parse("from", from)?)
            .subject(m.subject.clone());
        for to in &m.to {
            b = b.to(parse("to", to)?);
        }
        if !m.reply_to.is_empty() {
            b = b.reply_to(parse("reply-to", &m.reply_to)?);
        }
        // The custom headers are set after From/To/Subject with `raw_header`, which replaces an
        // existing value, with no reserved names.
        for (name, value) in &m.headers {
            let name = HeaderName::new_from_ascii(name.clone())
                .map_err(|e| MailError::Build(format!("header {name}: {e}")))?;
            b = b.raw_header(HeaderValue::new(name, value.clone()));
        }
        let plain = SinglePart::builder()
            .header(ContentType::TEXT_PLAIN)
            .body(m.text.clone());
        let html = SinglePart::builder()
            .header(ContentType::TEXT_HTML)
            .body(m.html.clone());
        let built = match (m.html.is_empty(), m.text.is_empty()) {
            (false, false) => {
                b.multipart(MultiPart::alternative().singlepart(plain).singlepart(html))
            }
            (false, true) => b.singlepart(html),
            _ => b.singlepart(plain),
        };
        built.map_err(|e| MailError::Build(e.to_string()))
    }
}

impl Mailer for SmtpMailer {
    fn send<'a>(&'a self, message: &'a Message) -> BoxFuture<'a, Result<(), MailError>> {
        Box::pin(async move {
            let mail = self.build(message)?;
            self.transport
                .send(mail)
                .await
                .map_err(|e| MailError::Send(e.to_string()))?;
            Ok(())
        })
    }
}
