//! API-key authentication shared by every entry point (HTTP API, SMTP
//! submission, hook adapters): hash the presented token, find the live key,
//! and resolve the account it acts for.

use uuid::Uuid;

use crate::apikey::{hash_token, KEY_PREFIX};
use crate::enqueue::Caller;
use crate::error::Result;
use crate::store::PgStore;

/// What a valid key lets a caller do, ready to turn into a [`Caller`].
#[derive(Debug, Clone)]
pub struct KeyContext {
    pub account_id: Uuid,
    pub api_key_id: Uuid,
    pub name: String,
    /// `full_access` or `sending_access`.
    pub permission: String,
    /// Domain name the key may send from, when restricted.
    pub restricted_domain: Option<String>,
    /// `sk_test_` key: simulated delivery, no domain required, not metered.
    pub test: bool,
}

impl KeyContext {
    pub fn is_full_access(&self) -> bool {
        self.permission == "full_access"
    }

    pub fn caller(&self) -> Caller {
        Caller {
            account_id: self.account_id,
            api_key_id: Some(self.api_key_id),
            restricted_domain: self.restricted_domain.clone(),
            test: self.test,
        }
    }
}

/// Resolve a presented `sk_...` token. `Ok(None)` for unknown, revoked or
/// malformed tokens. Updates `last_used_at` on success.
pub async fn authenticate_api_key(store: &PgStore, raw: &str) -> Result<Option<KeyContext>> {
    let token = raw.trim();
    if !token.starts_with(KEY_PREFIX) {
        return Ok(None);
    }
    let Some(key) = store.api_key_by_hash(&hash_token(token)).await? else {
        return Ok(None);
    };
    let restricted_domain = match (key.is_full_access(), key.domain_id) {
        (false, Some(domain_id)) => Some(store.domain_by_id(domain_id).await?.name),
        _ => None,
    };
    if let Err(e) = store.touch_api_key(key.id).await {
        tracing::debug!(error = %e, "last_used_at update failed");
    }
    Ok(Some(KeyContext {
        account_id: key.account_id,
        api_key_id: key.id,
        name: key.name,
        permission: key.permission,
        restricted_domain,
        test: key.is_test,
    }))
}
