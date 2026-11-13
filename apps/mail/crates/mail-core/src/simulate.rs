//! Test mode: a `Transport` that never connects anywhere and answers with
//! scripted SMTP outcomes chosen by the recipient's local part, plus the
//! worker branch that drives it.
//!
//! Magic recipients (on any of [`TEST_DOMAINS`]):
//! `delivered@` → 250, `bounced@` → 550 5.1.1, `soft-bounce@` (alias
//! `delayed@`) → 451 once then 250, `complained@` → 250 then a complaint,
//! `suppressed@` → treated as on the suppression list. Anything else is
//! accepted (250). Test sends never write to the suppression lists.

use std::collections::HashSet;
use std::sync::Mutex;

use async_trait::async_trait;
use mail_types::{DeliveryOutcome, Envelope, RecipientResult, Transport};
use serde_json::json;
use uuid::Uuid;

use crate::address::normalize;
use crate::error::Result;
use crate::events::emit;
use crate::model::{Email, EmailStatus};
use crate::verp::decode_return_path;
use crate::worker::Worker;

/// From-domain test keys may use without registering anything, and the
/// domains whose magic local parts are honoured.
pub const TEST_DOMAINS: &[&str] = &["test.scribase.dev", "sandbox.scribase.com"];

/// Host reported in `remote_host` for simulated results.
pub const SIMULATED_HOST: &str = "simulated.scribase.dev";

/// What a magic recipient asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scripted {
    Delivered,
    Bounced,
    SoftBounce,
    Complained,
    Suppressed,
}

/// Classify a recipient address. Non-magic addresses are `Delivered`.
pub fn script_for(rcpt: &str) -> Scripted {
    let addr = normalize(rcpt);
    let Some((local, domain)) = addr.rsplit_once('@') else {
        return Scripted::Delivered;
    };
    if !TEST_DOMAINS.contains(&domain) {
        return Scripted::Delivered;
    }
    match local {
        "bounced" | "bounce" => Scripted::Bounced,
        "soft-bounce" | "delayed" => Scripted::SoftBounce,
        "complained" | "complaint" => Scripted::Complained,
        "suppressed" => Scripted::Suppressed,
        _ => Scripted::Delivered,
    }
}

/// Stateless except for remembering which (email, recipient) pairs have
/// already received their one simulated 451.
#[derive(Default)]
pub struct SimulatedTransport {
    deferred_once: Mutex<HashSet<(Uuid, String)>>,
}

impl SimulatedTransport {
    pub fn new() -> Self {
        Self::default()
    }

    fn first_attempt(&self, email_id: Uuid, rcpt: &str) -> bool {
        let mut seen = match self.deferred_once.lock() {
            Ok(s) => s,
            Err(poisoned) => poisoned.into_inner(),
        };
        seen.insert((email_id, normalize(rcpt)))
    }

    fn result(
        rcpt: &str,
        code: u16,
        enhanced: &str,
        message: &str,
        outcome: DeliveryOutcome,
    ) -> RecipientResult {
        RecipientResult {
            rcpt: rcpt.to_string(),
            code,
            enhanced: Some(enhanced.to_string()),
            message: message.to_string(),
            outcome,
            remote_host: Some(SIMULATED_HOST.to_string()),
        }
    }
}

#[async_trait]
impl Transport for SimulatedTransport {
    async fn deliver(&self, envelope: &Envelope, _raw: &[u8]) -> Vec<RecipientResult> {
        let email_id = decode_return_path(&envelope.mail_from).unwrap_or(Uuid::nil());
        envelope
            .rcpt_to
            .iter()
            .map(|rcpt| match script_for(rcpt) {
                Scripted::Bounced => Self::result(
                    rcpt,
                    550,
                    "5.1.1",
                    "550 5.1.1 Simulated hard bounce: no such user",
                    DeliveryOutcome::Bounced,
                ),
                Scripted::SoftBounce if self.first_attempt(email_id, rcpt) => Self::result(
                    rcpt,
                    451,
                    "4.4.1",
                    "451 4.4.1 Simulated temporary failure, try again",
                    DeliveryOutcome::Deferred,
                ),
                _ => Self::result(
                    rcpt,
                    250,
                    "2.0.0",
                    "250 2.0.0 Simulated delivery",
                    DeliveryOutcome::Delivered,
                ),
            })
            .collect()
    }
}

impl Worker {
    /// One attempt for a test-mode email: scripted outcomes, same statuses
    /// and webhooks as a real send, nothing leaves the process.
    pub(crate) async fn process_test(&self, email: Email) -> Result<()> {
        let suppressed = self
            .store
            .suppressed_among(email.account_id, &email.pending_rcpts)
            .await?;
        let (scripted_suppressed, deliverable): (Vec<String>, Vec<String>) = email
            .pending_rcpts
            .iter()
            .filter(|r| !suppressed.contains(&normalize(r)))
            .cloned()
            .partition(|r| script_for(r) == Scripted::Suppressed);

        if !scripted_suppressed.is_empty() {
            emit(
                &self.store,
                &email,
                "email.suppressed",
                json!({ "suppressed": { "reason": "recipient is on the suppression list", "recipients": scripted_suppressed } }),
            )
            .await?;
        }
        if deliverable.is_empty() {
            self.store
                .finish_attempt(
                    email.id,
                    EmailStatus::Suppressed,
                    &[],
                    None,
                    Some("every recipient is on the suppression list"),
                )
                .await?;
            return Ok(());
        }

        let domain = match email.domain_id {
            Some(id) => self.store.domain_by_id(id).await.ok(),
            None => None,
        };
        let mut results = Vec::new();
        for rcpt in &deliverable {
            let raw = self.render(&email, domain.as_ref(), rcpt)?;
            let envelope = Envelope {
                mail_from: self.verp_return_path(&email, domain.as_ref()),
                rcpt_to: vec![rcpt.clone()],
            };
            results.extend(self.simulated.deliver(&envelope, &raw).await);
        }
        let complained: Vec<String> = results
            .iter()
            .filter(|r| {
                r.outcome == DeliveryOutcome::Delivered
                    && script_for(&r.rcpt) == Scripted::Complained
            })
            .map(|r| r.rcpt.clone())
            .collect();
        self.apply_results(&email, results, true).await?;
        if complained.is_empty() {
            return Ok(());
        }
        self.store
            .set_email_status(email.id, EmailStatus::Complained)
            .await?;
        emit(
            &self.store,
            &email,
            "email.complained",
            json!({ "complaint": { "message": "Simulated spam complaint", "recipients": complained } }),
        )
        .await
    }
}
