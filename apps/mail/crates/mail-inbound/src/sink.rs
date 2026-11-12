//! The boundary between the MX and the rest of Scribase Mail.
//! `mail-core` implements [`InboundSink`] on top of `record_inbound_event`;
//! [`LoggingSink`] is for development.

use std::net::IpAddr;

use async_trait::async_trait;
use serde::Serialize;

/// Authentication outcome summary for one received message.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AuthSummary {
    pub spf: String,
    /// `(signing domain, result)` for every DKIM-Signature.
    pub dkim: Vec<(String, String)>,
    pub dmarc: String,
    pub dmarc_policy: String,
    pub arc: String,
    /// The full `Authentication-Results:` header we add.
    pub header: String,
}

/// A message accepted for a mailbox on an inbound-enabled domain.
#[derive(Debug, Clone, Serialize)]
pub struct ReceivedMessage {
    pub id: String,
    pub domain: String,
    pub mail_from: String,
    pub rcpt_to: Vec<String>,
    pub remote_ip: IpAddr,
    pub helo: String,
    pub tls: bool,
    pub auth: AuthSummary,
    pub from_header: Option<String>,
    pub subject: Option<String>,
    pub message_id: Option<String>,
    pub size: usize,
    /// Where the raw message was stored (`pg:<id>` or a file path), if anywhere.
    pub stored_at: Option<String>,
    /// Raw message including the `Authentication-Results` and `Received` we prepended.
    #[serde(skip)]
    pub raw: Vec<u8>,
}

/// Details of one DSN recipient entry (RFC 3464).
#[derive(Debug, Clone, Serialize)]
pub struct BounceDetail {
    pub recipient: String,
    pub action: String,
    pub status: String,
    pub diagnostic: Option<String>,
    pub remote_mta: Option<String>,
    pub reporting_mta: Option<String>,
    pub reporter_ip: IpAddr,
}

impl BounceDetail {
    /// An otherwise empty detail for a bounce whose body had no RFC 3464 fields.
    pub fn plain(action: &str, diagnostic: impl Into<String>, reporter_ip: IpAddr) -> Self {
        BounceDetail {
            recipient: String::new(),
            action: action.to_owned(),
            status: String::new(),
            diagnostic: Some(diagnostic.into()),
            remote_mta: None,
            reporting_mta: None,
            reporter_ip,
        }
    }
}

/// Details of one ARF complaint (RFC 5965).
#[derive(Debug, Clone, Default, Serialize)]
pub struct ComplaintDetail {
    pub feedback_type: String,
    pub user_agent: Option<String>,
    pub source_ip: Option<String>,
    pub original_mail_from: Option<String>,
    pub original_rcpt_to: Option<String>,
    pub arrival_date: Option<String>,
    pub reported_domain: Option<String>,
    pub original_message_id: Option<String>,
    pub reporter: String,
}

/// Receives the results of inbound processing.
#[async_trait]
pub trait InboundSink: Send + Sync {
    /// A DSN arrived for the message with VERP id `id`. `hard` means suppress.
    async fn bounce(&self, id: &str, hard: bool, detail: BounceDetail);
    /// A feedback-loop complaint arrived for message `id`.
    async fn complaint(&self, id: &str, detail: ComplaintDetail);
    /// An ordinary message was accepted for a mailbox.
    async fn received(&self, msg: ReceivedMessage);
}

/// Logs everything through `tracing`.
#[derive(Debug, Default, Clone, Copy)]
pub struct LoggingSink;

#[async_trait]
impl InboundSink for LoggingSink {
    async fn bounce(&self, id: &str, hard: bool, detail: BounceDetail) {
        tracing::info!(
            target: "mail_inbound::sink",
            id, hard, recipient = %detail.recipient, action = %detail.action, status = %detail.status,
            diagnostic = ?detail.diagnostic, "BOUNCE"
        );
    }

    async fn complaint(&self, id: &str, detail: ComplaintDetail) {
        tracing::info!(
            target: "mail_inbound::sink",
            id, feedback_type = %detail.feedback_type, source_ip = ?detail.source_ip,
            original_rcpt = ?detail.original_rcpt_to, reporter = %detail.reporter, "COMPLAINT"
        );
    }

    async fn received(&self, msg: ReceivedMessage) {
        tracing::info!(
            target: "mail_inbound::sink",
            id = %msg.id, domain = %msg.domain, from = %msg.mail_from, to = ?msg.rcpt_to,
            tls = msg.tls, spf = %msg.auth.spf, dkim = ?msg.auth.dkim, dmarc = %msg.auth.dmarc,
            arc = %msg.auth.arc, subject = ?msg.subject, size = msg.size, stored_at = ?msg.stored_at,
            "RECEIVED"
        );
    }
}
