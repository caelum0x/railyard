//! The one place this crate touches `mail-core`: the admin API-key check
//! (shared `mail_core::authenticate_api_key`) and the per-account send
//! through `mail_core::CoreSender` (the same queue as `POST /emails`).

use std::sync::Arc;

use axum::http::HeaderMap;
use mail_core::{authenticate_api_key, CoreConfig, CoreSender, PgStore};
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

/// `Authorization: Bearer sk_...` with `full_access`, resolved exactly like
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
        .filter(|t| !t.is_empty())
        .ok_or_else(|| HookError::Unauthorized("API key is invalid".into()))?;
    let key = authenticate_api_key(store, token)
        .await?
        .ok_or_else(|| HookError::Unauthorized("API key is invalid".into()))?;
    if !key.is_full_access() {
        return Err(HookError::Forbidden(
            "This API key is restricted to sending emails".into(),
        ));
    }
    Ok(AdminKey {
        account_id: key.account_id,
        api_key_id: key.api_key_id,
        name: key.name,
    })
}

/// Enqueue a hook email on behalf of the project's account.
pub async fn send_for_account(
    store: &PgStore,
    cfg: &Arc<CoreConfig>,
    account_id: Uuid,
    email: OutgoingEmail,
) -> std::result::Result<String, SendError> {
    CoreSender::for_account(store.clone(), cfg.clone(), account_id)
        .send(email)
        .await
}

/// Validate a `from` mailbox with mail-core's parser.
pub fn validate_from(from: &str) -> Result<String> {
    mail_core::address::Mailbox::parse(from)
        .map(|m| m.to_header())
        .map_err(|e| HookError::Unprocessable(format!("`from`: {e}")))
}
