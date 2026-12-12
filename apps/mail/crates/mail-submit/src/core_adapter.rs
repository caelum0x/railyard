//! The one place this crate touches `mail-core`: key authentication, the
//! sender-domain policy check at `MAIL FROM`, and handing the finished
//! message to the queue through `mail_core::enqueue_raw`.

use std::sync::Arc;

use mail_core::model::Tag;
use mail_core::{authenticate_api_key, enqueue_raw, CoreConfig, CoreError, PgStore};
use mail_types::SenderApprover;
use uuid::Uuid;

pub use mail_core::KeyContext;

use crate::error::Reply;

/// Tag every SMTP submission carries (`source=smtp`).
pub fn source_tag() -> Tag {
    Tag {
        name: "source".into(),
        value: "smtp".into(),
    }
}

/// Everything the SMTP sessions need from the rest of Scribase Mail.
#[derive(Clone)]
pub struct CoreDeps {
    pub store: PgStore,
    pub cfg: Arc<CoreConfig>,
    /// Approves a From address on the outbound relay before queuing (same
    /// gap as `POST /emails`, see `mail_types::SenderApprover`); `None`
    /// when OCI onboarding is off (`OCI_ONBOARDING` unset) or this binary
    /// runs standalone without it wired.
    pub approver: Option<Arc<dyn SenderApprover>>,
}

impl CoreDeps {
    /// Verify an `sk_` key exactly like `Authorization: Bearer` does on the
    /// HTTP API (shared `mail_core::authenticate_api_key`).
    pub async fn authenticate_api_key(&self, raw: &str) -> Result<Option<KeyContext>, CoreError> {
        authenticate_api_key(&self.store, raw).await
    }

    /// May this key send from `domain`? Restricted keys: exact match. Test
    /// keys: anything. Other keys: the domain must be registered to the
    /// key's account and verified (or trusted in dev). Checked at `MAIL FROM`
    /// so a wrong sender is refused before the client uploads the body;
    /// `enqueue_raw` repeats the check on the `From:` header.
    pub async fn sender_domain_allowed(
        &self,
        key: &KeyContext,
        domain: &str,
    ) -> Result<bool, CoreError> {
        let domain = domain.to_ascii_lowercase();
        if let Some(restricted) = &key.restricted_domain {
            return Ok(restricted.eq_ignore_ascii_case(&domain));
        }
        if key.test {
            return Ok(true);
        }
        Ok(
            match self.store.domain_by_name(key.account_id, &domain).await? {
                Some(d) => d.is_verified() || self.cfg.trust_unverified_domains,
                None => false,
            },
        )
    }

    /// Queue the finished RFC 5322 bytes verbatim for the envelope
    /// recipients (same DKIM signing, suppression, webhooks, metering and
    /// logs as `POST /emails`; the client's `Message-ID` is kept).
    pub async fn enqueue(
        &self,
        key: &KeyContext,
        raw: &[u8],
        rcpts: &[String],
    ) -> Result<Uuid, Reply> {
        match enqueue_raw(
            &self.store,
            &self.cfg,
            &key.caller(),
            raw,
            rcpts,
            vec![source_tag()],
            self.approver.as_deref(),
        )
        .await
        {
            Ok(email) => Ok(email.id),
            Err(e) => Err(map_core_error(e)),
        }
    }
}

/// Translate domain errors into SMTP replies.
pub fn map_core_error(e: CoreError) -> Reply {
    match e {
        CoreError::Suppressed(addr) => {
            Reply::new(550, "5.1.1", format!("Recipient <{addr}> is suppressed"))
        }
        CoreError::UnverifiedDomain(d) => {
            Reply::sender_rejected(&format!("Sender domain {d} is not verified"))
        }
        CoreError::DomainRestricted(d) => {
            Reply::sender_rejected(&format!("This API key may only send from {d}"))
        }
        CoreError::AccountInactive(status) => {
            Reply::sender_rejected(&format!("Account is {status}; sending is disabled"))
        }
        CoreError::Forbidden(m) => Reply::sender_rejected(&m),
        CoreError::QuotaExceeded(m) | CoreError::Throttled(m) => Reply::new(452, "4.7.1", m),
        CoreError::Sandboxed(m) => Reply::new(550, "5.7.1", m),
        CoreError::ContentBlocked(m) | CoreError::DisposableEmail(m) => Reply::new(550, "5.7.1", m),
        CoreError::Validation(m) | CoreError::MissingField(m) => Reply::message_rejected(&m),
        CoreError::Conflict(m) => Reply::message_rejected(&m),
        CoreError::NotFound { kind } => Reply::message_rejected(&format!("{kind} not found")),
        CoreError::Dns(_) | CoreError::Crypto(_) | CoreError::Database(_) => {
            tracing::error!(error = %e, "core failure during submission");
            Reply::temp_failure("Temporary internal failure, try again later")
        }
    }
}
