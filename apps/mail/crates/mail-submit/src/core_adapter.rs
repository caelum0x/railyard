//! The one place this crate touches `mail-core`. If mail-core's key or
//! enqueue API moves again (e.g. a public `authenticate_api_key(pool, raw)`),
//! only this file changes.

use std::sync::Arc;

use mail_core::apikey::{hash_token, KEY_PREFIX};
use mail_core::enqueue::SendRequest;
use mail_core::{enqueue, Caller, CoreConfig, CoreError, PgStore};
use uuid::Uuid;

use crate::error::Reply;

/// What an authenticated SMTP session knows about its API key.
#[derive(Debug, Clone)]
pub struct KeyContext {
    pub account_id: Uuid,
    pub api_key_id: Uuid,
    pub key_name: String,
    /// `sending_access` keys bound to one domain may only send from it.
    pub restricted_domain: Option<String>,
    /// `sk_test_` keys: any From domain, simulated delivery, not metered.
    pub test: bool,
}

impl KeyContext {
    pub fn caller(&self) -> Caller {
        Caller {
            account_id: self.account_id,
            api_key_id: Some(self.api_key_id),
            restricted_domain: self.restricted_domain.clone(),
            test: self.test,
        }
    }
}

/// Everything the SMTP sessions need from the rest of Scribase Mail.
#[derive(Clone)]
pub struct CoreDeps {
    pub store: PgStore,
    pub cfg: Arc<CoreConfig>,
}

impl CoreDeps {
    /// Verify an `sk_` key exactly like `Authorization: Bearer` does on the
    /// HTTP API: SHA-256 of the token looked up among non-revoked keys.
    pub async fn authenticate_api_key(&self, raw: &str) -> Result<Option<KeyContext>, CoreError> {
        let token = raw.trim();
        if !token.starts_with(KEY_PREFIX) {
            return Ok(None);
        }
        let Some(key) = self.store.api_key_by_hash(&hash_token(token)).await? else {
            return Ok(None);
        };
        let restricted_domain = match (key.is_full_access(), key.domain_id) {
            (false, Some(domain_id)) => Some(self.store.domain_by_id(domain_id).await?.name),
            _ => None,
        };
        let store = self.store.clone();
        let key_id = key.id;
        tokio::spawn(async move {
            if let Err(e) = store.touch_api_key(key_id).await {
                tracing::debug!(error = %e, "last_used_at update failed");
            }
        });
        Ok(Some(KeyContext {
            account_id: key.account_id,
            api_key_id: key.id,
            key_name: key.name,
            restricted_domain,
            test: key.is_test,
        }))
    }

    /// May this key send from `domain`? Restricted keys: exact match. Test
    /// keys: anything. Other keys: the domain must be registered to the
    /// key's account and verified (or trusted in dev).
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
        Ok(match self.store.domain_by_name(key.account_id, &domain).await? {
            Some(d) => d.is_verified() || self.cfg.trust_unverified_domains,
            None => false,
        })
    }

    /// Put a parsed message on the normal queue (same DKIM signing,
    /// suppression, tracking, webhooks, metering and logs as `POST /emails`).
    pub async fn enqueue(&self, key: &KeyContext, req: SendRequest) -> Result<Uuid, Reply> {
        match enqueue::enqueue(&self.store, &self.cfg, &key.caller(), req).await {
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
        CoreError::QuotaExceeded(m) => Reply::new(452, "4.7.1", m),
        CoreError::Validation(m) | CoreError::MissingField(m) => Reply::message_rejected(&m),
        CoreError::Conflict(m) => Reply::message_rejected(&m),
        CoreError::NotFound { kind } => Reply::message_rejected(&format!("{kind} not found")),
        CoreError::Dns(_) | CoreError::Crypto(_) | CoreError::Database(_) => {
            tracing::error!(error = %e, "core failure during submission");
            Reply::temp_failure("Temporary internal failure, try again later")
        }
    }
}
