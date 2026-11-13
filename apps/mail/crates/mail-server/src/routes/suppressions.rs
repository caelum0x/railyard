//! `/suppressions`: the account's own list. Hard bounces and complaints also
//! sit on a global list that this API neither shows nor edits.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use mail_core::address::Mailbox;
use mail_core::store::AuditRecord;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::{Auth, Capability};
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/suppressions", get(list).post(create))
        .route("/suppressions/{address}", axum::routing::delete(delete))
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    limit: Option<i64>,
    /// Substring search over address and reason (case-insensitive).
    q: Option<String>,
}

/// Longest search string accepted for `?q=`.
const MAX_QUERY_LEN: usize = 200;

async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let limit = q.limit.unwrap_or(100).clamp(1, 1000);
    if q.q.as_deref().is_some_and(|s| s.len() > MAX_QUERY_LEN) {
        return Err(ApiError::validation(format!(
            "`q` must be at most {MAX_QUERY_LEN} characters."
        )));
    }
    let rows = state
        .store
        .list_suppressions(auth.account_id(), limit, q.q.as_deref())
        .await?;
    Ok(Json(views::list(
        rows.iter().map(views::suppression).collect(),
        false,
    )))
}

#[derive(Debug, Deserialize)]
struct CreateSuppression {
    email: Option<String>,
}

/// Manual suppression (reason `manual`); never touches the global list.
async fn create(
    State(state): State<AppState>,
    auth: Auth,
    body: Json<CreateSuppression>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    auth.require(Capability::Manage)?;
    let raw = body
        .0
        .email
        .as_deref()
        .ok_or_else(|| ApiError::missing_field("`email` is required."))?;
    let address = Mailbox::parse(raw)?.address.to_ascii_lowercase();
    state
        .store
        .suppress(auth.account_id(), &address, "manual", None, None)
        .await?;
    state
        .store
        .audit(AuditRecord {
            account_id: auth.account_id(),
            actor: &auth.actor(),
            action: "suppression.added",
            target_type: "suppression",
            target_id: Some(address.clone()),
            detail: json!({ "reason": "manual" }),
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "object": "suppression", "email": address, "reason": "manual" })),
    ))
}

async fn delete(
    State(state): State<AppState>,
    auth: Auth,
    Path(address): Path<String>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let address = Mailbox::parse(&address)?.address.to_ascii_lowercase();
    if !state.store.unsuppress(auth.account_id(), &address).await? {
        return Err(ApiError::not_found());
    }
    state
        .store
        .audit(AuditRecord {
            account_id: auth.account_id(),
            actor: &auth.actor(),
            action: "suppression.removed",
            target_type: "suppression",
            target_id: Some(address.clone()),
            detail: json!({}),
        })
        .await?;
    Ok(Json(
        json!({ "object": "suppression", "email": address, "deleted": true }),
    ))
}
