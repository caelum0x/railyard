//! Validate an outgoing email and put it on the queue. `POST /emails`,
//! `POST /emails/batch` and the internal [`CoreSender`] all go through here.

use std::sync::Arc;

use async_trait::async_trait;
use mail_types::{EmailSender, OutgoingEmail, SendError};
use uuid::Uuid;

use crate::account::{Account, AccountStatus, SYSTEM_ACCOUNT_ID};
use crate::address::normalize;
use crate::config::CoreConfig;
use crate::error::{CoreError, Result};
use crate::model::{Email, Tag};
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

/// The account must be active; real sends must be under its caps.
pub(crate) async fn check_account(store: &PgStore, caller: &Caller) -> Result<Account> {
    let account = store.account_by_id(caller.account_id).await?;
    if account.status() != AccountStatus::Active {
        return Err(CoreError::AccountInactive(account.status.clone()));
    }
    if caller.test {
        return Ok(account);
    }
    let limits = account.limits();
    if limits.emails_per_day.is_some() || limits.emails_per_month.is_some() {
        let (today, month) = store.usage_today_and_month(account.id).await?;
        if limits.emails_per_day.is_some_and(|cap| today >= cap) {
            return Err(CoreError::QuotaExceeded(
                "Daily email limit reached for this account.".into(),
            ));
        }
        if limits.emails_per_month.is_some_and(|cap| month >= cap) {
            return Err(CoreError::QuotaExceeded(
                "Monthly email limit reached for this account.".into(),
            ));
        }
    }
    Ok(account)
}

/// Database-side checks (account active + under caps, domain registered and
/// verified unless test mode, suppression) then insert and meter.
pub async fn enqueue(
    store: &PgStore,
    cfg: &CoreConfig,
    caller: &Caller,
    req: SendRequest,
) -> Result<Email> {
    let (mut prepared, from_domain) = validate(req, caller)?;
    check_account(store, caller).await?;

    let domain = store
        .domain_by_name(caller.account_id, &from_domain)
        .await?;
    prepared.row.domain_id = match domain {
        Some(d) if d.is_verified() || cfg.trust_unverified_domains => Some(d.id),
        // Test keys may send from any domain; nothing leaves the system.
        Some(d) if caller.test => Some(d.id),
        None if caller.test => None,
        _ => return Err(CoreError::UnverifiedDomain(from_domain)),
    };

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
    let email = store.insert_email(prepared.row).await?;
    store
        .bump_usage(caller.account_id, caller.test, recipients)
        .await?;
    Ok(email)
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
        match enqueue(&self.store, &self.cfg, &caller, req).await {
            Ok(e) => Ok(e.id.to_string()),
            Err(CoreError::Suppressed(_)) => Err(SendError::Suppressed),
            Err(CoreError::UnverifiedDomain(_)) => Err(SendError::UnverifiedDomain),
            Err(e) => Err(SendError::Other(e.to_string())),
        }
    }
}
