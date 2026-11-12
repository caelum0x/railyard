//! The smarthost relay transport: lettre over STARTTLS (port 587), the way
//! OCI Email Delivery wants it. Implements `mail_types::Transport` so the
//! worker never talks to lettre directly.

use std::time::Duration;

use async_trait::async_trait;
use lettre::address::Envelope as LettreEnvelope;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use mail_types::{DeliveryOutcome, Envelope, RecipientResult, Transport};

use crate::error::{CoreError, Result};

/// SMTP relay settings from `SMTP_*` env vars.
#[derive(Clone, Debug)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Dev only: `SMTP_TLS=off` talks plaintext to a local sink.
    pub tls: bool,
}

/// lettre-backed relay. One instance is shared by all worker tasks.
pub struct RelayTransport {
    inner: AsyncSmtpTransport<Tokio1Executor>,
    host: String,
}

impl RelayTransport {
    pub fn new(cfg: &SmtpConfig) -> Result<Self> {
        let smtp_err = |e: lettre::transport::smtp::Error| {
            CoreError::validation(format!("SMTP relay config: {e}"))
        };
        let builder = if cfg.tls {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host).map_err(smtp_err)?
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(cfg.host.as_str())
        };
        let mut builder = builder
            .port(cfg.port)
            .timeout(Some(Duration::from_secs(30)));
        if let (Some(user), Some(pass)) = (&cfg.username, &cfg.password) {
            builder = builder.credentials(Credentials::new(user.clone(), pass.clone()));
        }
        Ok(Self {
            inner: builder.build(),
            host: cfg.host.clone(),
        })
    }

    fn result(
        &self,
        rcpt: &str,
        code: u16,
        enhanced: Option<String>,
        message: String,
        outcome: DeliveryOutcome,
    ) -> RecipientResult {
        RecipientResult {
            rcpt: rcpt.to_string(),
            code,
            enhanced,
            message,
            outcome,
            remote_host: Some(self.host.clone()),
        }
    }
}

fn parse_address(s: &str) -> std::result::Result<Address, String> {
    s.parse::<Address>()
        .map_err(|e| format!("invalid address `{s}`: {e}"))
}

/// Pull an enhanced status code like `5.1.1` out of a reply line.
fn enhanced_code(message: &str) -> Option<String> {
    message
        .split_whitespace()
        .find(|tok| {
            let parts: Vec<&str> = tok.split('.').collect();
            parts.len() == 3
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_string)
}

/// One SMTP transaction's answer, shared by every recipient in the envelope.
struct Outcome {
    code: u16,
    enhanced: Option<String>,
    message: String,
    outcome: DeliveryOutcome,
}

impl Outcome {
    fn local(message: String, outcome: DeliveryOutcome) -> Self {
        Self {
            code: 0,
            enhanced: None,
            message,
            outcome,
        }
    }
}

/// Build the lettre envelope; a malformed recipient is a bounce, a malformed
/// sender is our bug and therefore deferred for a retry after a fix.
fn lettre_envelope(envelope: &Envelope) -> std::result::Result<LettreEnvelope, Outcome> {
    let rcpts: Vec<Address> = envelope
        .rcpt_to
        .iter()
        .map(|r| parse_address(r))
        .collect::<std::result::Result<_, _>>()
        .map_err(|m| Outcome::local(m, DeliveryOutcome::Bounced))?;
    let from = parse_address(&envelope.mail_from)
        .map_err(|m| Outcome::local(m, DeliveryOutcome::Deferred))?;
    LettreEnvelope::new(Some(from), rcpts)
        .map_err(|e| Outcome::local(e.to_string(), DeliveryOutcome::Bounced))
}

fn classify(
    result: std::result::Result<
        lettre::transport::smtp::response::Response,
        lettre::transport::smtp::Error,
    >,
) -> Outcome {
    match result {
        Ok(resp) => {
            let message = resp.message().collect::<Vec<_>>().join(" ");
            let code = resp.code().to_string().parse::<u16>().unwrap_or(250);
            Outcome {
                code,
                enhanced: enhanced_code(&message),
                message,
                outcome: DeliveryOutcome::Delivered,
            }
        }
        Err(e) => {
            let code = e
                .status()
                .and_then(|c| c.to_string().parse::<u16>().ok())
                .unwrap_or(0);
            let outcome = if e.is_permanent() {
                DeliveryOutcome::Bounced
            } else {
                DeliveryOutcome::Deferred
            };
            let message = e.to_string();
            Outcome {
                code,
                enhanced: enhanced_code(&message),
                message,
                outcome,
            }
        }
    }
}

#[async_trait]
impl Transport for RelayTransport {
    async fn deliver(&self, envelope: &Envelope, raw: &[u8]) -> Vec<RecipientResult> {
        // A relay answers once for the whole transaction, so every recipient
        // in this envelope shares the outcome.
        let o = match lettre_envelope(envelope) {
            Ok(env) => classify(self.inner.send_raw(&env, raw).await),
            Err(local) => local,
        };
        envelope
            .rcpt_to
            .iter()
            .map(|r| self.result(r, o.code, o.enhanced.clone(), o.message.clone(), o.outcome))
            .collect()
    }
}
