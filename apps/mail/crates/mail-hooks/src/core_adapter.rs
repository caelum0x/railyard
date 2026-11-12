//! The one place this crate touches `mail-core`: admin API-key checks and
//! the per-account sender that hands messages to the queue. If mail-core
//! grows a public `authenticate_api_key(pool, raw)`, only this file changes.

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::HeaderMap;
use mail_core::apikey::{hash_token, KEY_PREFIX};
use mail_core::{CoreConfig, CoreSender, PgStore};
use mail_types::{EmailSender, OutgoingEmail, SendError};
use uuid::Uuid;

use crate::error::{HookError, Result};

/// Who is calling the admin endpoints.
#[derive(Debug, Clone)]
pub struct AdminKey {
    pub account_id: Uuid,
    pub api_key_id: Uuid,
    pub name: String,
}

/// `Authorization: Bearer sk_...` with `full_access`, checked the same way
/// the HTTP API does.
pub async fn authenticate_admin(store: &PgStore, headers: &HeaderMap) -> Result<AdminKey> {
    let header = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| HookError::Unauthorized("Missing API key".into()))?;
    let token = header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.starts_with(KEY_PREFIX))
        .ok_or_else(|| HookError::Unauthorized("API key is invalid".into()))?;
    let key = store
        .api_key_by_hash(&hash_token(token))
        .await?
        .ok_or_else(|| HookError::Unauthorized("API key is invalid".into()))?;
    if !key.is_full_access() {
        return Err(HookError::Forbidden(
            "This API key is restricted to sending emails".into(),
        ));
    }
    Ok(AdminKey {
        account_id: key.account_id,
        api_key_id: key.id,
        name: key.name,
    })
}

/// Sends a hook email on behalf of the project's account.
#[async_trait]
pub trait HookSender: Send + Sync {
    async fn send(&self, account_id: Uuid, email: OutgoingEmail) -> std::result::Result<String, SendError>;
}

/// The default: mail-core's own queue, `CoreSender::for_account`.
pub struct CoreHookSender {
    store: PgStore,
    cfg: Arc<CoreConfig>,
}

impl CoreHookSender {
    pub fn shared(store: PgStore, cfg: Arc<CoreConfig>) -> Arc<dyn HookSender> {
        Arc::new(Self { store, cfg })
    }
}

#[async_trait]
impl HookSender for CoreHookSender {
    async fn send(&self, account_id: Uuid, email: OutgoingEmail) -> std::result::Result<String, SendError> {
        CoreSender::for_account(self.store.clone(), self.cfg.clone(), account_id)
            .send(email)
            .await
    }
}

/// Validate a `from` mailbox with mail-core's parser.
pub fn validate_from(from: &str) -> Result<String> {
    mail_core::address::Mailbox::parse(from)
        .map(|m| m.to_header())
        .map_err(|e| HookError::Unprocessable(format!("`from`: {e}")))
}
