//! Turns relay replies into decisions: which failures are the relay's
//! problem (fail over), which are the sender's (clear error, no silent
//! bounce) and which belong to one recipient (keep, never fail over).

use mail_types::{DeliveryOutcome, RecipientResult};

use crate::reply::Reply;

/// Prefix on every result message that describes a relay-side rejection of
/// the whole message (sender/content), so `mail-core` can tell it apart from
/// a recipient bounce and must NOT suppress the recipient. Defined in
/// `mail-types` so the pipeline needs no dependency on this crate.
pub use mail_types::RELAY_REJECTED_PREFIX;

/// Why a relay refused the whole transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectKind {
    /// OCI: the From/MAIL FROM address is not an approved sender.
    UnapprovedSender,
    /// Message exceeds the relay's size limit.
    TooLarge,
    /// Relay content policy (spam, forbidden attachment, ...).
    Content,
    /// Any other permanent refusal at MAIL FROM / DATA.
    Other,
}

impl RejectKind {
    pub fn label(self) -> &'static str {
        match self {
            RejectKind::UnapprovedSender => "sender not approved on relay (add it as an approved sender)",
            RejectKind::TooLarge => "message too large for relay",
            RejectKind::Content => "relay content policy rejected the message",
            RejectKind::Other => "relay refused the message",
        }
    }
}

/// Why a relay attempt should move on to the next relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayFailure {
    /// Connect / TLS / greeting / EHLO / AUTH / i-o before DATA.
    Connection(String),
    /// The relay answered 4xx to MAIL FROM or DATA (busy, throttled).
    Transient(String),
    /// The relay said our daily quota is used up.
    QuotaExhausted(String),
}

impl RelayFailure {
    pub fn message(&self) -> &str {
        match self {
            RelayFailure::Connection(m) | RelayFailure::Transient(m) | RelayFailure::QuotaExhausted(m) => m,
        }
    }
}

fn text_has(reply: &Reply, needles: &[&str]) -> bool {
    let t = reply.message().to_ascii_lowercase();
    needles.iter().any(|n| t.contains(n))
}

/// Classifies a permanent (5xx) reply to MAIL FROM / DATA / end-of-data.
pub fn reject_kind(reply: &Reply) -> RejectKind {
    if text_has(reply, &["approved sender", "not approved", "sender address rejected", "not authorized to send", "unauthorized sender", "not allowed to send"]) {
        return RejectKind::UnapprovedSender;
    }
    if reply.code == 552 || text_has(reply, &["too large", "size limit", "exceeds", "message size"]) {
        return RejectKind::TooLarge;
    }
    if text_has(reply, &["spam", "content", "blocked", "policy", "virus", "attachment"]) {
        return RejectKind::Content;
    }
    RejectKind::Other
}

/// True when a 4xx reply means "quota for today used up" rather than "busy".
pub fn is_quota_reply(reply: &Reply) -> bool {
    text_has(reply, &["quota", "daily", "limit exceeded", "too many messages", "sending limit"])
}

/// One `RecipientResult` for every recipient describing a relay rejection.
/// Outcome is `Deferred` on purpose: this is not the recipient's fault, so
/// mail-core must not suppress them; it should mark the message `failed`
/// when it sees `RELAY_REJECTED_PREFIX` (see README, mail-core hook).
pub fn rejected_results(rcpts: &[String], relay: &str, phase: &str, reply: &Reply, kind: RejectKind) -> Vec<RecipientResult> {
    let message = format!(
        "{RELAY_REJECTED_PREFIX} {relay} {phase}: {} — {}",
        kind.label(),
        reply.message()
    );
    rcpts
        .iter()
        .map(|r| RecipientResult {
            rcpt: r.clone(),
            code: reply.code,
            enhanced: reply.enhanced.clone(),
            message: message.clone(),
            outcome: DeliveryOutcome::Deferred,
            remote_host: Some(relay.to_owned()),
        })
        .collect()
}

/// Deferred result for every recipient when no relay could take the message.
pub fn unavailable_results(rcpts: &[String], detail: &str) -> Vec<RecipientResult> {
    rcpts
        .iter()
        .map(|r| RecipientResult {
            rcpt: r.clone(),
            code: 451,
            enhanced: Some("4.4.1".into()),
            message: format!("no relay available: {detail}"),
            outcome: DeliveryOutcome::Deferred,
            remote_host: None,
        })
        .collect()
}

/// `true` when a result carries a relay rejection rather than a recipient outcome.
pub fn is_relay_rejection(result: &RecipientResult) -> bool {
    result.is_relay_rejection()
}
