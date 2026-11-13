//! The send worker: claims due emails, renders one DKIM-signed copy per
//! recipient, hands it to the `Transport`, and turns per-recipient results into
//! status / retry / suppression decisions. Test-mode emails take the
//! simulated branch in `simulate.rs` instead.

use std::sync::Arc;
use std::time::Duration;

use mail_types::{DeliveryOutcome, Envelope, RecipientResult, Transport};
use serde_json::json;
use time::OffsetDateTime;

use crate::address::{normalize, Mailbox};
use crate::config::{send_backoff_secs, CoreConfig};
use crate::dkim::{sign_message, DkimSigner};
use crate::error::{CoreError, Result};
use crate::events::emit;
use crate::mime::{build_message, MessageParts};
use crate::model::{Domain, Email, EmailStatus};
use crate::reputation::review_account;
use crate::simulate::{SimulatedTransport, TEST_DOMAINS};
use crate::store::PgStore;
use crate::timefmt::rfc2822;
use crate::tokens::{unsubscribe_token, SigningSecret, UnsubscribeClaim};
use crate::tracking::{append_open_pixel, rewrite_links};
use crate::verp::encode_return_path;

/// Retry delay for simulated soft bounces, so test runs settle quickly.
const TEST_RETRY_SECS: u64 = 5;

/// Recipient results of one attempt, bucketed by outcome.
#[derive(Default)]
pub(crate) struct Sorted<'a> {
    accepted: Vec<&'a RecipientResult>,
    deferred: Vec<&'a RecipientResult>,
    bounced: Vec<&'a RecipientResult>,
    /// The relay refused the whole message (`[relay-rejected] …`): terminal
    /// `failed`, never a retry, never a recipient suppression.
    rejected: Vec<&'a RecipientResult>,
}

/// Everything a worker needs; cheap to clone. Build with [`Worker::new`].
#[derive(Clone)]
pub struct Worker {
    pub store: PgStore,
    pub cfg: Arc<CoreConfig>,
    pub secret: SigningSecret,
    pub transport: Arc<dyn Transport>,
    pub(crate) simulated: Arc<SimulatedTransport>,
}

impl Worker {
    pub fn new(
        store: PgStore,
        cfg: Arc<CoreConfig>,
        secret: SigningSecret,
        transport: Arc<dyn Transport>,
    ) -> Self {
        Self {
            store,
            cfg,
            secret,
            transport,
            simulated: Arc::new(SimulatedTransport::new()),
        }
    }

    /// Loop forever, sleeping briefly when the queue is empty.
    pub async fn run(self) {
        loop {
            match self.store.claim_due_emails(10).await {
                Ok(batch) if batch.is_empty() => {
                    tokio::time::sleep(Duration::from_millis(1500)).await
                }
                Ok(batch) => {
                    for email in batch {
                        let id = email.id;
                        if let Err(e) = self.process(email).await {
                            tracing::error!(email = %id, error = %e, "send attempt errored");
                            let _ = self.defer_after_error(id, &e.to_string()).await;
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "send worker: claim failed");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }

    /// One attempt for one email.
    async fn process(&self, email: Email) -> Result<()> {
        if email.test {
            return self.process_test(email).await;
        }
        let suppressed = self
            .store
            .suppressed_among(email.account_id, &email.pending_rcpts)
            .await?;
        let rcpts: Vec<String> = email
            .pending_rcpts
            .iter()
            .filter(|r| !suppressed.contains(&normalize(r)))
            .cloned()
            .collect();
        if rcpts.is_empty() {
            return self.suppress_all(&email).await;
        }
        let domain = match self.load_domain(&email).await? {
            Some(d) => d,
            None => return self.fail(&email, "sender domain is not verified").await,
        };

        let mut results = Vec::new();
        for rcpt in &rcpts {
            let raw = self.render(&email, Some(&domain), rcpt)?;
            let envelope = Envelope {
                mail_from: self.return_path(&email, Some(&domain)),
                rcpt_to: vec![rcpt.clone()],
            };
            results.extend(self.transport.deliver(&envelope, &raw).await);
        }
        self.apply_results(&email, results, self.cfg.transport_is_final_hop)
            .await
    }

    async fn load_domain(&self, email: &Email) -> Result<Option<Domain>> {
        let Some(domain_id) = email.domain_id else {
            return Ok(None);
        };
        let domain = self.store.domain_by_id(domain_id).await?;
        Ok((domain.is_verified() || self.cfg.trust_unverified_domains).then_some(domain))
    }

    /// Envelope sender for a real send: the fixed relay-approved address when
    /// configured, otherwise the VERP address.
    pub(crate) fn return_path(&self, email: &Email, domain: Option<&Domain>) -> String {
        match &self.cfg.fixed_return_path {
            Some(fixed) => fixed.clone(),
            None => self.verp_return_path(email, domain),
        }
    }

    /// `bounces+<id>@<bounce domain>`; test mode always uses this so the
    /// simulated transport can recover the email id.
    pub(crate) fn verp_return_path(&self, email: &Email, domain: Option<&Domain>) -> String {
        let bounce_domain = self
            .cfg
            .bounce_domain
            .clone()
            .unwrap_or_else(|| match domain {
                Some(d) => format!("{}.{}", d.return_path, d.name),
                None => TEST_DOMAINS[0].to_string(),
            });
        encode_return_path(email.id, &bounce_domain)
    }

    /// Build the copy destined for `rcpt`; DKIM-signed when a domain is known.
    pub(crate) fn render(
        &self,
        email: &Email,
        domain: Option<&Domain>,
        rcpt: &str,
    ) -> Result<Vec<u8>> {
        let base = self.cfg.public_base_url.trim_end_matches('/');
        let (click, open) = domain
            .map(|d| (d.click_tracking, d.open_tracking))
            .unwrap_or((false, false));
        let html = email.html.as_deref().map(|h| {
            let h = if click {
                rewrite_links(h, base, email.id, &self.secret)
            } else {
                h.to_string()
            };
            if open {
                append_open_pixel(&h, base, email.id, &self.secret)
            } else {
                h
            }
        });
        let claim = UnsubscribeClaim {
            email_id: email.id,
            recipient: rcpt.to_string(),
        };
        let unsubscribe = format!(
            "{base}/unsubscribe/{}",
            unsubscribe_token(&self.secret, &claim)
        );
        let custom: Vec<(String, String)> = email
            .headers
            .0
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect();
        let date = rfc2822(OffsetDateTime::now_utc());
        let parts = MessageParts {
            from: &email.from_address,
            to: &email.to_addresses,
            cc: &email.cc,
            reply_to: &email.reply_to,
            subject: &email.subject,
            date: &date,
            message_id: &email.message_id,
            html: html.as_deref(),
            text: email.text.as_deref(),
            attachments: &email.attachments.0,
            custom_headers: &custom,
            list_unsubscribe: Some(&unsubscribe),
        };
        // Submitted-as-bytes messages are signed verbatim; API sends are
        // rendered from the structured columns.
        let raw = match &email.raw_message {
            Some(bytes) => bytes.clone(),
            None => build_message(&parts, &email.id.simple().to_string()),
        };
        let Some(domain) = domain else {
            return Ok(raw);
        };
        let signer = DkimSigner {
            domain: &domain.name,
            selector: &domain.dkim_selector,
            private_key_pem: &domain.dkim_private_key_pem,
        };
        sign_message(&signer, &raw)
    }

    /// Turn per-recipient outcomes into the email's next state. `final_hop`
    /// decides whether a 250 means `delivered` (direct MTA, simulation) or
    /// only `sent` (relay).
    pub(crate) async fn apply_results(
        &self,
        email: &Email,
        results: Vec<RecipientResult>,
        final_hop: bool,
    ) -> Result<()> {
        let sorted = self.record_outcomes(email, &results).await?;
        if let Some(rejected) = sorted.rejected.first() {
            // The relay (not a recipient) refused the message: the sender must
            // act (approve the address, shrink the message), so retrying or
            // suppressing anyone would be wrong.
            return self.fail(email, &rejected.message).await;
        }
        self.handle_bounces(email, &sorted.bounced).await?;

        let attempts_after = email.attempts + 1;
        if !sorted.deferred.is_empty() && attempts_after < CoreConfig::MAX_SEND_ATTEMPTS {
            return self.defer(email, &sorted, attempts_after).await;
        }
        self.finalize(email, &sorted, final_hop).await
    }

    /// Persist every recipient result and bucket them by outcome.
    async fn record_outcomes<'a>(
        &self,
        email: &Email,
        results: &'a [RecipientResult],
    ) -> Result<Sorted<'a>> {
        let mut sorted = Sorted::default();
        for r in results {
            self.store.insert_delivery(email, r).await?;
            if r.is_relay_rejection() {
                sorted.rejected.push(r);
                continue;
            }
            match r.outcome {
                DeliveryOutcome::Delivered => sorted.accepted.push(r),
                DeliveryOutcome::Deferred => sorted.deferred.push(r),
                DeliveryOutcome::Bounced => sorted.bounced.push(r),
            }
        }
        Ok(sorted)
    }

    /// Hard bounces: suppress the address (real sends only) and fire
    /// `email.bounced`.
    async fn handle_bounces(&self, email: &Email, bounced: &[&RecipientResult]) -> Result<()> {
        for r in bounced {
            let detail = format!("{} {}", r.code, r.message);
            if !email.test {
                self.store
                    .suppress(
                        email.account_id,
                        &r.rcpt,
                        "hard_bounce",
                        Some(email.id),
                        Some(&detail),
                    )
                    .await?;
            }
            let extra = json!({ "bounce": {
                "type": "Permanent", "subType": "General",
                "message": r.message, "code": r.code, "recipients": [r.rcpt],
            }});
            emit(&self.store, email, "email.bounced", extra).await?;
        }
        if !bounced.is_empty() && !email.test {
            if let Err(e) = review_account(&self.store, email.account_id, "bounce").await {
                tracing::warn!(account = %email.account_id, error = %e, "reputation review failed");
            }
        }
        Ok(())
    }

    /// Some recipients were deferred: keep them pending and back off.
    async fn defer(&self, email: &Email, sorted: &Sorted<'_>, attempts_after: i32) -> Result<()> {
        let deferred: Vec<String> = sorted.deferred.iter().map(|r| r.rcpt.clone()).collect();
        let wait = if email.test {
            TEST_RETRY_SECS
        } else {
            send_backoff_secs(attempts_after) as u64
        };
        let next = OffsetDateTime::now_utc() + Duration::from_secs(wait);
        let err = sorted.deferred.first().map(|r| r.message.as_str());
        self.store
            .finish_attempt(
                email.id,
                EmailStatus::DeliveryDelayed,
                &deferred,
                Some(next),
                err,
            )
            .await?;
        tracing::info!(email = %email.id, deferred = deferred.len(), retry_at = %next, "delivery delayed");
        emit(
            &self.store,
            email,
            "email.delivery_delayed",
            json!({ "recipients": deferred }),
        )
        .await
    }

    /// No recipient is pending any more: settle the final status + event.
    async fn finalize(&self, email: &Email, sorted: &Sorted<'_>, final_hop: bool) -> Result<()> {
        let (status, event) = if !sorted.accepted.is_empty() {
            if final_hop {
                (EmailStatus::Delivered, Some("email.delivered"))
            } else {
                (EmailStatus::Sent, Some("email.sent"))
            }
        } else if !sorted.bounced.is_empty() && sorted.deferred.is_empty() {
            (EmailStatus::Bounced, None)
        } else {
            (EmailStatus::Failed, Some("email.failed"))
        };
        let last_error = sorted
            .deferred
            .iter()
            .chain(&sorted.bounced)
            .next()
            .map(|r| format!("{} {}", r.code, r.message));
        self.store
            .finish_attempt(email.id, status, &[], None, last_error.as_deref())
            .await?;
        tracing::info!(email = %email.id, status = status.as_str(), accepted = sorted.accepted.len(), bounced = sorted.bounced.len(), test = email.test, "send attempt finished");
        let Some(event) = event else {
            return Ok(());
        };
        let rcpts =
            |list: &[&RecipientResult]| list.iter().map(|r| r.rcpt.clone()).collect::<Vec<_>>();
        let extra = match status {
            EmailStatus::Failed => {
                json!({ "failed": { "reason": last_error, "recipients": rcpts(&sorted.deferred) } })
            }
            _ => json!({ "recipients": rcpts(&sorted.accepted) }),
        };
        if status == EmailStatus::Delivered {
            // A final hop implies the message was handed over too.
            emit(&self.store, email, "email.sent", extra.clone()).await?;
        }
        emit(&self.store, email, event, extra).await
    }

    async fn fail(&self, email: &Email, reason: &str) -> Result<()> {
        self.store
            .finish_attempt(email.id, EmailStatus::Failed, &[], None, Some(reason))
            .await?;
        tracing::warn!(email = %email.id, reason, "email failed");
        emit(
            &self.store,
            email,
            "email.failed",
            json!({ "failed": { "reason": reason } }),
        )
        .await
    }

    /// Every remaining recipient is on a suppression list.
    async fn suppress_all(&self, email: &Email) -> Result<()> {
        let reason = "every remaining recipient is on the suppression list";
        self.store
            .finish_attempt(email.id, EmailStatus::Suppressed, &[], None, Some(reason))
            .await?;
        emit(
            &self.store,
            email,
            "email.suppressed",
            json!({ "suppressed": { "reason": reason, "recipients": email.pending_rcpts } }),
        )
        .await
    }

    /// An internal error (not an SMTP reply): back off and retry.
    async fn defer_after_error(&self, id: uuid::Uuid, error: &str) -> Result<()> {
        let email = self.store.email_by_id(id).await?;
        if email.attempts + 1 >= CoreConfig::MAX_SEND_ATTEMPTS {
            return self.fail(&email, error).await;
        }
        let next = OffsetDateTime::now_utc()
            + Duration::from_secs(send_backoff_secs(email.attempts + 1) as u64);
        self.store
            .finish_attempt(
                id,
                EmailStatus::DeliveryDelayed,
                &email.pending_rcpts,
                Some(next),
                Some(error),
            )
            .await
    }
}

/// Validate that a `from` header can be parsed (used by callers that build
/// `Mailbox`es from stored headers).
pub fn parse_from(from: &str) -> Result<Mailbox> {
    Mailbox::parse(from)
        .map_err(|e| CoreError::validation(format!("stored from address invalid: {e}")))
}
