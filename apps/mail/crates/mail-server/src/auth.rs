//! Authentication and authorization. Two credentials are accepted:
//!
//! * `Authorization: Bearer sk_...` — an API key; it names its account.
//! * `Authorization: Bearer <mail-auth session JWT>` plus `X-Account-Id` —
//!   a signed-in dashboard user; the account comes from the header and the
//!   user's membership decides the role.
//!
//! [`Auth`] is the account-scoped extractor every resource route uses.
//! [`UserAuth`] is the JWT-only extractor for `/accounts` (create, list mine)
//! where no account exists yet.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use mail_core::account::{Account, Actor, Role};
use mail_core::apikey::hash_token;
use mail_core::model::ApiKey;
use mail_core::{Caller, PgStore};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// Header carrying the account a JWT caller is acting on.
pub const ACCOUNT_HEADER: &str = "x-account-id";

/// What a route needs permission for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// GET anything in the account.
    Read,
    /// Enqueue email, read one email by id.
    Send,
    /// Webhook endpoint CRUD.
    Webhooks,
    /// API keys, domains, suppressions, account settings.
    Manage,
    /// Members and invitations (signed-in owners/admins only).
    Members,
}

/// Who is calling.
#[derive(Debug, Clone)]
pub enum Principal {
    ApiKey(ApiKey),
    User {
        user_id: String,
        email: String,
        role: Role,
    },
}

/// The authenticated, account-scoped caller.
#[derive(Debug, Clone)]
pub struct Auth {
    pub account: Account,
    pub principal: Principal,
    /// Domain name the key is restricted to (sending_access + domain_id).
    pub restricted_domain: Option<String>,
}

impl Auth {
    pub fn account_id(&self) -> Uuid {
        self.account.id
    }

    /// Test-mode callers (an `sk_test_` key) get simulated delivery.
    pub fn is_test(&self) -> bool {
        matches!(&self.principal, Principal::ApiKey(k) if k.is_test)
    }

    pub fn caller(&self) -> Caller {
        Caller {
            account_id: self.account.id,
            api_key_id: match &self.principal {
                Principal::ApiKey(k) => Some(k.id),
                Principal::User { .. } => None,
            },
            restricted_domain: self.restricted_domain.clone(),
            test: self.is_test(),
        }
    }

    pub fn actor(&self) -> Actor {
        match &self.principal {
            Principal::ApiKey(k) => Actor {
                kind: "api_key",
                id: k.id.to_string(),
                label: Some(k.name.clone()),
            },
            Principal::User { user_id, email, .. } => Actor {
                kind: "user",
                id: user_id.clone(),
                label: Some(email.clone()),
            },
        }
    }

    /// Scope for `Idempotency-Key`: the key, or the account for users.
    pub fn idempotency_scope(&self) -> Uuid {
        match &self.principal {
            Principal::ApiKey(k) => k.id,
            Principal::User { .. } => self.account.id,
        }
    }

    pub fn allows(&self, cap: Capability) -> bool {
        match &self.principal {
            Principal::ApiKey(k) if k.is_full_access() => cap != Capability::Members,
            Principal::ApiKey(_) => cap == Capability::Send,
            Principal::User { role, .. } => match cap {
                Capability::Read => true,
                Capability::Send | Capability::Webhooks => role.can_send(),
                Capability::Manage | Capability::Members => role.can_manage(),
            },
        }
    }

    pub fn require(&self, cap: Capability) -> Result<(), ApiError> {
        if self.allows(cap) {
            return Ok(());
        }
        Err(match &self.principal {
            Principal::ApiKey(_) if cap == Capability::Members => ApiError::forbidden(
                "Members are managed by signed-in owners and admins, not by API keys.",
            ),
            Principal::ApiKey(_) => ApiError::restricted_api_key(),
            Principal::User { role, .. } => ApiError::forbidden(format!(
                "Your role ({}) does not allow this action.",
                role.as_str()
            )),
        })
    }

    /// Legacy name kept for route code: full-access keys and managing users.
    pub fn require_full_access(&self) -> Result<(), ApiError> {
        self.require(Capability::Manage)
    }
}

/// A signed-in user with no account selected (JWT only).
#[derive(Debug, Clone)]
pub struct UserAuth {
    pub user_id: String,
    pub email: String,
}

impl UserAuth {
    pub fn actor(&self) -> Actor {
        Actor {
            kind: "user",
            id: self.user_id.clone(),
            label: Some(self.email.clone()),
        }
    }
}

fn bearer_token(parts: &Parts) -> Result<&str, ApiError> {
    let header = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .ok_or_else(ApiError::missing_api_key)?
        .to_str()
        .map_err(|_| ApiError::invalid_api_key())?;
    header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(ApiError::missing_api_key)
}

fn is_api_key(token: &str) -> bool {
    token.starts_with(mail_core::apikey::KEY_PREFIX)
}

/// Verify a JWT and return `(sub, email)`.
async fn verify_session(state: &AppState, token: &str) -> Result<(String, String), ApiError> {
    let verifier = state
        .jwt
        .as_ref()
        .ok_or_else(|| ApiError::unauthorized("Session login is not configured on this server."))?;
    let claims = verifier.verify(token).await.map_err(|e| {
        tracing::debug!(error = %e, "session token rejected");
        ApiError::unauthorized("Session token is invalid or expired.")
    })?;
    Ok((claims.sub, claims.email.to_ascii_lowercase()))
}

/// Pending invitations addressed to this (verified) email become
/// memberships the moment the user shows up.
async fn claim_invites(store: &PgStore, user_id: &str, email: &str) -> Result<(), ApiError> {
    for invite in store.pending_invites_for_email(email).await? {
        if store
            .accept_invite(invite.id, user_id, email)
            .await?
            .is_some()
        {
            tracing::info!(account = %invite.account_id, email, role = %invite.role, "invitation accepted on login");
            store
                .audit(mail_core::store::AuditRecord {
                    account_id: invite.account_id,
                    actor: &Actor {
                        kind: "user",
                        id: user_id.to_string(),
                        label: Some(email.to_string()),
                    },
                    action: "member.joined",
                    target_type: "member",
                    target_id: Some(user_id.to_string()),
                    detail: serde_json::json!({ "email": email, "role": invite.role }),
                })
                .await?;
        }
    }
    Ok(())
}

async fn auth_from_api_key(state: &AppState, token: &str) -> Result<Auth, ApiError> {
    let key = state
        .store
        .api_key_by_hash(&hash_token(token))
        .await?
        .ok_or_else(ApiError::invalid_api_key)?;
    if !state.limiter.allow(key.id) {
        return Err(ApiError::rate_limited());
    }
    let account = state.store.account_by_id(key.account_id).await?;
    let restricted_domain = match (key.is_full_access(), key.domain_id) {
        (false, Some(domain_id)) => Some(state.store.domain_by_id(domain_id).await?.name),
        _ => None,
    };
    let store = state.store.clone();
    let key_id = key.id;
    tokio::spawn(async move {
        if let Err(e) = store.touch_api_key(key_id).await {
            tracing::debug!(error = %e, "last_used_at update failed");
        }
    });
    Ok(Auth {
        account,
        principal: Principal::ApiKey(key),
        restricted_domain,
    })
}

async fn auth_from_session(state: &AppState, parts: &Parts, token: &str) -> Result<Auth, ApiError> {
    let (user_id, email) = verify_session(state, token).await?;
    let account_id = parts
        .headers
        .get(ACCOUNT_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(ApiError::missing_account_id)?
        .parse::<Uuid>()
        .map_err(|_| ApiError::bad_request("`X-Account-Id` must be a UUID."))?;
    if !state.limiter.allow(account_id) {
        return Err(ApiError::rate_limited());
    }
    claim_invites(&state.store, &user_id, &email).await?;
    let member = state
        .store
        .member(account_id, &user_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let account = state.store.account_by_id(account_id).await?;
    Ok(Auth {
        account,
        principal: Principal::User {
            user_id,
            email,
            role: member.role(),
        },
        restricted_domain: None,
    })
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(parts)?;
        if is_api_key(token) {
            auth_from_api_key(state, token).await
        } else {
            auth_from_session(state, parts, token).await
        }
    }
}

impl FromRequestParts<AppState> for UserAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(parts)?;
        if is_api_key(token) {
            return Err(ApiError::unauthorized(
                "This endpoint needs a signed-in user (session token), not an API key.",
            ));
        }
        let (user_id, email) = verify_session(state, token).await?;
        let bucket = Uuid::parse_str(&user_id).unwrap_or(Uuid::nil());
        if !state.limiter.allow(bucket) {
            return Err(ApiError::rate_limited());
        }
        claim_invites(&state.store, &user_id, &email).await?;
        Ok(UserAuth { user_id, email })
    }
}
