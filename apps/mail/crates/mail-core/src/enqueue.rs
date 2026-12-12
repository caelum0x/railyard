//! Validate an outgoing email and put it on the queue. `POST /emails`,
//! `POST /emails/batch` and the internal [`CoreSender`] all go through here.

use std::sync::Arc;

use async_trait::async_trait;
use mail_types::{EmailSender, OutgoingEmail, SenderApprover, SendError};
use uuid::Uuid;

use crate::account::{Account, AccountStatus, SYSTEM_ACCOUNT_ID};
use crate::address::{normalize, Mailbox};
use crate::config::CoreConfig;
use crate::error::{CoreError, Result};
use crate::model::{Domain, Email, Tag};
use crate::policy::{self, SendInput};
use crate::store::PgStore;

pub use crate::request::{validate, AttachmentInput, OneOrMany, Prepared, SendRequest};

/// Who is enqueueing: the account, the API key (if any), its domain
/// restriction, and whether this is a test-mode send.
#[derive(Debug, Clone)]
pub struct Caller {
    pub account_id: Uuid,
    pub api_key_id: Option<Uuid>,
    pub restricted_domain: Option<String>,
    /// Test keys: no domain required, simulated delivery, not metered.
    pub test: bool,
}

impl Default for Caller {
    /// Internal senders act for the system account.
    fn default() -> Self {
        Self::for_account(SYSTEM_ACCOUNT_ID)
    }
}

impl Caller {
    pub fn for_account(account_id: Uuid) -> Self {
        Self {
            account_id,
            api_key_id: None,
            restricted_domain: None,
            test: false,
        }
    }
}

/// The account must be active. Quotas, sandbox, warm-up and content checks
/// live in [`crate::policy::enforce`]; this is the cheap pre-check callers
/// use before doing work.
pub(crate) async fn check_account(store: &PgStore, caller: &Caller) -> Result<Account> {
    let account = store.account_by_id(caller.account_id).await?;
    if account.status() != AccountStatus::Active {
        return Err(CoreError::AccountInactive(account.status.clone()));
    }
    Ok(account)
}

/// Resolve the sender's domain row: verified (or dev-trusted) for real
/// sends; anything or nothing for test keys, since nothing leaves.
pub(crate) async fn resolve_domain(
    store: &PgStore,
    cfg: &CoreConfig,
    caller: &Caller,
    from_domain: &str,
) -> Result<Option<Domain>> {
    let domain = store.domain_by_name(caller.account_id, from_domain).await?;
    match domain {
        Some(d) if d.is_verified() || cfg.trust_unverified_domains || caller.test => Ok(Some(d)),
        None if caller.test => Ok(None),
        _ => Err(CoreError::UnverifiedDomain(from_domain.to_string())),
    }
}

/// Database-side checks (account active, domain registered and verified
/// unless test mode, send policy, suppression) then insert and meter.
///
/// `approver`, when given, is asked to approve `row.from_address` on the
/// outbound relay before the message is queued, so a first-ever send from a
/// freshly verified domain is not rejected by the relay for a sender it has
/// never seen (see [`mail_types::SenderApprover`]). `None` for test sends
/// and internal system senders, which never reach a real relay or already
/// use a pre-approved address.
pub async fn enqueue(
    store: &PgStore,
    cfg: &CoreConfig,
    caller: &Caller,
    req: SendRequest,
    approver: Option<&dyn SenderApprover>,
) -> Result<Email> {
    let (mut prepared, from_domain) = validate(req, caller)?;
    check_account(store, caller).await?;
    let domain = resolve_domain(store, cfg, caller, &from_domain).await?;
    prepared.row.domain_id = domain.as_ref().map(|d| d.id);
    if let (Some(approver), false, Some(domain)) = (approver, caller.test, domain.as_ref()) {
        if domain.is_verified() {
            // `row.from_address` is the full header (`"Name" <addr>` or
            // bare); OCI's Sender API wants the bare address, the same
            // shape `from_addresses_for_domain` extracts on read-back.
            if let Ok(mailbox) = Mailbox::parse(&prepared.row.from_address) {
                approver.ensure_sender(&mailbox.address).await;
            }
        }
    }

    let row = &prepared.row;
    let size_bytes = row
        .attachments
        .iter()
        .map(|a| a.content.len())
        .sum::<usize>()
        + row.html.as_ref().map_or(0, String::len)
        + row.text.as_ref().map_or(0, String::len);
    policy::enforce(
        store,
        cfg,
        caller,
        &SendInput {
            from_header: &row.from_address,
            from_domain: &from_domain,
            domain: domain.as_ref(),
            rcpts: &row.pending_rcpts,
            subject: &row.subject,
            html: row.html.as_deref(),
            text: row.text.as_deref(),
            attachments: &row.attachments,
            raw: None,
            size_bytes,
        },
    )
    .await?;

    let suppressed = store
        .suppressed_among(caller.account_id, &prepared.row.pending_rcpts)
        .await?;
    let remaining: Vec<String> = prepared
        .row
        .pending_rcpts
        .iter()
        .filter(|r| !suppressed.contains(&normalize(r)))
        .cloned()
        .collect();
    if remaining.is_empty() {
        let first = prepared
            .row
            .pending_rcpts
            .first()
            .cloned()
            .unwrap_or_default();
        return Err(CoreError::Suppressed(first));
    }
    prepared.row.pending_rcpts = remaining;
    let recipients = prepared.row.pending_rcpts.len() as i64;
    if !caller.test {
        // Atomic at the final, post-suppression recipient count, and before
        // the row exists — an insufficient balance here leaves nothing
        // inserted and nothing debited.
        policy::charge_prepaid_balance(store, cfg, caller.account_id, recipients).await?;
    }
    let email = store.insert_email(prepared.row).await?;
    store
        .bump_usage(caller.account_id, caller.test, recipients)
        .await?;
    Ok(email)
}

/// Resend-style error name for policy refusals surfaced through `SendError`.
fn kind_of(e: &CoreError) -> &'static str {
    match e {
        CoreError::QuotaExceeded(_) => "quota_exceeded",
        CoreError::Sandboxed(_) => "sandbox_restricted",
        CoreError::ContentBlocked(_) => "content_blocked",
        _ => "error",
    }
}

/// Internal sender used by the auth crate: same validation, same queue.
pub struct CoreSender {
    store: PgStore,
    cfg: Arc<CoreConfig>,
    account_id: Uuid,
}

impl CoreSender {
    /// Sends for the system account (`SYSTEM_ACCOUNT_ID`).
    pub fn new(store: PgStore, cfg: Arc<CoreConfig>) -> Self {
        Self::for_account(store, cfg, SYSTEM_ACCOUNT_ID)
    }

    /// Sends on behalf of one account.
    pub fn for_account(store: PgStore, cfg: Arc<CoreConfig>, account_id: Uuid) -> Self {
        Self {
            store,
            cfg,
            account_id,
        }
    }
}

#[async_trait]
impl EmailSender for CoreSender {
    async fn send(&self, email: OutgoingEmail) -> std::result::Result<String, SendError> {
        let req = SendRequest {
            from: Some(email.from),
            to: OneOrMany::Many(email.to),
            subject: Some(email.subject),
            html: email.html,
            text: email.text,
            reply_to: email.reply_to.map(OneOrMany::One).unwrap_or_default(),
            tags: email
                .tags
                .into_iter()
                .map(|(name, value)| Tag { name, value })
                .collect(),
            ..SendRequest::default()
        };
        let caller = Caller::for_account(self.account_id);
        // Internal system sends (magic links, OTP, alerts) always use our
        // own already-approved addresses, so no approver is needed here.
        match enqueue(&self.store, &self.cfg, &caller, req, None).await {
            Ok(e) => Ok(e.id.to_string()),
            Err(CoreError::Suppressed(_)) => Err(SendError::Suppressed),
            Err(CoreError::UnverifiedDomain(_)) => Err(SendError::UnverifiedDomain),
            Err(
                e @ (CoreError::QuotaExceeded(_)
                | CoreError::Sandboxed(_)
                | CoreError::ContentBlocked(_)),
            ) => Err(SendError::Other(format!("{}: {e}", kind_of(&e)))),
            Err(e) => Err(SendError::Other(e.to_string())),
        }
    }
}
