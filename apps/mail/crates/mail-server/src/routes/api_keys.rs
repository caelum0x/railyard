//! `/api-keys`: create (token shown once; `"mode": "test"` mints an
//! `sk_test_` key), list, delete. Owner/admin or a full-access key.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use mail_core::apikey;
use mail_core::store::{AuditRecord, NewApiKeyRow};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::{Auth, Capability};
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api-keys", post(create).get(list))
        .route("/api-keys/{id}", axum::routing::delete(delete))
}

#[derive(Debug, Deserialize)]
struct CreateKey {
    name: Option<String>,
    permission: Option<String>,
    domain_id: Option<Uuid>,
    /// `live` (default) or `test`.
    mode: Option<String>,
}

/// Validated `(name, permission, is_test)` from the create body.
fn validate_create(body: &CreateKey) -> Result<(&str, String, bool), ApiError> {
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::missing_field("`name` is required."))?;
    if name.len() > 50 {
        return Err(ApiError::validation(
            "`name` must be at most 50 characters.",
        ));
    }
    let permission = body
        .permission
        .clone()
        .unwrap_or_else(|| "full_access".into());
    if !matches!(permission.as_str(), "full_access" | "sending_access") {
        return Err(ApiError::validation(
            "`permission` must be `full_access` or `sending_access`.",
        ));
    }
    let is_test = match body.mode.as_deref().map(str::trim) {
        None | Some("live") => false,
        Some("test") => true,
        Some(_) => return Err(ApiError::validation("`mode` must be `live` or `test`.")),
    };
    Ok((name, permission, is_test))
}

async fn create(
    State(state): State<AppState>,
    auth: Auth,
    body: Json<CreateKey>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    auth.require(Capability::Manage)?;
    let (name, permission, is_test) = validate_create(&body.0)?;
    let domain_id = match (permission.as_str(), body.0.domain_id) {
        ("sending_access", Some(id)) => {
            Some(state.store.account_domain(auth.account_id(), id).await?.id)
        }
        ("full_access", Some(_)) => {
            return Err(ApiError::validation(
                "`domain_id` is only used with `sending_access`.",
            ))
        }
        _ => None,
    };
    let generated = apikey::generate_with(is_test);
    let key = state
        .store
        .insert_api_key(NewApiKeyRow {
            account_id: auth.account_id(),
            name,
            hash: &generated.hash,
            prefix: &generated.prefix,
            permission: &permission,
            domain_id,
            is_test,
        })
        .await?;
    tracing::info!(key = %key.id, account = %key.account_id, name = %key.name, permission = %key.permission, test = key.is_test, "api key created");
    state
        .store
        .audit(AuditRecord {
            account_id: auth.account_id(),
            actor: &auth.actor(),
            action: "api_key.created",
            target_type: "api_key",
            target_id: Some(key.id.to_string()),
            detail: json!({ "name": key.name, "permission": key.permission, "mode": if key.is_test { "test" } else { "live" }, "key_prefix": key.key_prefix }),
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": key.id,
            "object": "api_key",
            "token": generated.token,
            "mode": if key.is_test { "test" } else { "live" },
        })),
    ))
}

async fn list(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let keys = state.store.list_api_keys(auth.account_id()).await?;
    Ok(Json(views::list(
        keys.iter().map(views::api_key_summary).collect(),
        false,
    )))
}

async fn delete(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let key = state.store.revoke_api_key(auth.account_id(), id).await?;
    state
        .store
        .audit(AuditRecord {
            account_id: auth.account_id(),
            actor: &auth.actor(),
            action: "api_key.revoked",
            target_type: "api_key",
            target_id: Some(id.to_string()),
            detail: json!({ "name": key.name, "key_prefix": key.key_prefix }),
        })
        .await?;
    Ok(Json(views::deleted("api_key", id)))
}
