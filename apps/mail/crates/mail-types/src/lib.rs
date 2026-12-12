//! Shared contract between the sending pipeline (`mail-core`) and the
//! auth module (`mail-auth`). Auth only ever enqueues mail through
//! [`EmailSender`]; it never talks to SMTP directly.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// One message to enqueue. Mirrors the subset of the Resend-compatible
/// `POST /emails` body that internal callers need.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutgoingEmail {
    pub from: String,
    pub to: Vec<String>,
    pub subject: String,
    pub html: Option<String>,
    pub text: Option<String>,
    pub reply_to: Option<String>,
    /// Free-form tags, e.g. `[("category", "magic_link")]`.
    pub tags: Vec<(String, String)>,
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("recipient is suppressed")]
    Suppressed,
    #[error("sender domain is not verified")]
    UnverifiedDomain,
    #[error("send failed: {0}")]
    Other(String),
}

/// Enqueue a message for delivery and return its email id.
#[async_trait]
pub trait EmailSender: Send + Sync {
    async fn send(&self, email: OutgoingEmail) -> Result<String, SendError>;
}

/// Make a From address usable on the outbound relay *before* a message that
/// uses it is handed to the worker, closing the gap where a domain's DNS
/// (and the relay's own DKIM key) are verified but the exact address has
/// never been registered with the relay's control plane (OCI Email
/// Delivery approves senders one exact address at a time — see
/// `mail-oci/src/senders.rs`). Without this, the *first* send from any
/// address a customer has not used before is rejected by the relay even on
/// a fully DNS-verified domain, because approval previously only happened
/// reactively on the next `POST /domains/{id}/verify` call.
///
/// Implementations must be best-effort and must never block or fail a
/// send: the relay itself still enforces approval, and a rejected send is
/// already classified cleanly (`RecipientResult::is_relay_rejection`)
/// rather than bounced to the recipient.
#[async_trait]
pub trait SenderApprover: Send + Sync {
    async fn ensure_sender(&self, address: &str);
}

/// SMTP envelope for one delivery attempt (may differ from the headers).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    /// MAIL FROM (return-path, VERP-encoded for bounce tracking).
    pub mail_from: String,
    pub rcpt_to: Vec<String>,
}

/// Outcome for one recipient of one delivery attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipientResult {
    pub rcpt: String,
    /// SMTP reply code, e.g. 250, 451, 550. 0 if no reply (connect failure).
    pub code: u16,
    /// Enhanced status code, e.g. "5.1.1", when the server gave one.
    pub enhanced: Option<String>,
    pub message: String,
    pub outcome: DeliveryOutcome,
    /// Host that answered, e.g. "gmail-smtp-in.l.google.com".
    pub remote_host: Option<String>,
}

/// Prefix a relay transport puts on `RecipientResult::message` when the
/// *relay* refused the whole message (unapproved sender, size, content).
/// Such a result is not the recipient's fault: the sending pipeline marks the
/// email `failed` and never suppresses the recipient.
pub const RELAY_REJECTED_PREFIX: &str = "[relay-rejected]";

impl RecipientResult {
    /// `true` when this result describes a relay-side rejection rather than a
    /// recipient outcome (see [`RELAY_REJECTED_PREFIX`]).
    pub fn is_relay_rejection(&self) -> bool {
        self.message.starts_with(RELAY_REJECTED_PREFIX)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryOutcome {
    Delivered,
    /// Retry later (4xx, timeouts, connect failures).
    Deferred,
    /// Hard failure (5xx); suppress hard bounces.
    Bounced,
}

/// How a fully-signed RFC 5322 message leaves the system: either a
/// smarthost relay (OCI Email Delivery) or our own direct-to-MX MTA.
#[async_trait]
pub trait Transport: Send + Sync {
    async fn deliver(&self, envelope: &Envelope, raw: &[u8]) -> Vec<RecipientResult>;
}
