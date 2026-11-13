//! `/webhooks`: endpoint CRUD plus the per-endpoint delivery log
//! (`GET /webhooks/{id}/deliveries`). Secrets are `whsec_...`, returned on
//! create and on get so a lost secret can be recovered. Owner/admin/developer
//! or a full-access key.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mail_core::store::{AuditRecord, WebhookPatch};
use mail_core::{apikey, webhooks};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::{Auth, Capability};
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/webhooks", post(create).get(list))
        .route("/webhooks/{id}", get(get_one).patch(update).delete(delete))
        .route("/webhooks/{id}/deliveries", get(deliveries))
}

#[derive(Debug, Deserialize)]
struct DeliveriesQuery {
    limit: Option<i64>,
}

/// Recent deliveries to one endpoint (newest first): event, email, result,
/// HTTP status, attempts, timestamps.
async fn deliveries(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Query(q): Query<DeliveriesQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    // Ownership first: another tenant's endpoint is a 404, not an empty list.
    state.store.account_webhook(auth.account_id(), id).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let rows = state
        .store
        .webhook_deliveries_for_endpoint(auth.account_id(), id, limit)
        .await?;
    Ok(Json(views::list(
        rows.iter().map(views::webhook_delivery).collect(),
        false,
    )))
}

async fn audit(
    state: &AppState,
    auth: &Auth,
    action: &str,
    id: Uuid,
    detail: Value,
) -> Result<(), ApiError> {
    state
        .store
        .audit(AuditRecord {
            account_id: auth.account_id(),
            actor: &auth.actor(),
            action,
            target_type: "webhook",
            target_id: Some(id.to_string()),
            detail,
        })
        .await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct CreateWebhook {
    endpoint: Option<String>,
    #[serde(default)]
    events: Vec<String>,
}

async fn create(
    State(state): State<AppState>,
    auth: Auth,
    body: Json<CreateWebhook>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    auth.require(Capability::Webhooks)?;
    let endpoint = body
        .0
        .endpoint
        .as_deref()
        .ok_or_else(|| ApiError::missing_field("`endpoint` is required."))?;
    let url = webhooks::validate_endpoint_url(&state.cfg, endpoint)?;
    let events = webhooks::validate_events(&body.0.events)?;
    mail_core::policy::check_resource_limit(&state.store, &state.cfg, &auth.account, "webhook")
        .await?;
    let secret = apikey::generate_webhook_secret();
    let hook = state
        .store
        .insert_webhook(auth.account_id(), &url, &events, &secret)
        .await?;
    tracing::info!(webhook = %hook.id, account = %hook.account_id, url = %hook.url, "webhook created");
    audit(
        &state,
        &auth,
        "webhook.created",
        hook.id,
        json!({ "endpoint": hook.url, "events": hook.events }),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "object": "webhook", "id": hook.id, "signing_secret": hook.secret })),
    ))
}

async fn list(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let hooks = state.store.list_webhooks(auth.account_id()).await?;
    Ok(Json(views::list(
        hooks.iter().map(views::webhook_summary).collect(),
        false,
    )))
}

async fn get_one(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let hook = state.store.account_webhook(auth.account_id(), id).await?;
    // The secret is only shown to callers who could create one.
    if auth.allows(Capability::Webhooks) {
        Ok(Json(views::webhook_with_secret(&hook)))
    } else {
        Ok(Json(views::webhook_summary(&hook)))
    }
}

#[derive(Debug, Deserialize)]
struct UpdateWebhook {
    endpoint: Option<String>,
    events: Option<Vec<String>>,
    status: Option<String>,
}

async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
    body: Json<UpdateWebhook>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Webhooks)?;
    let url = match &body.0.endpoint {
        Some(e) => Some(webhooks::validate_endpoint_url(&state.cfg, e)?),
        None => None,
    };
    let events = match &body.0.events {
        Some(e) => Some(webhooks::validate_events(e)?),
        None => None,
    };
    if let Some(s) = &body.0.status {
        if !matches!(s.as_str(), "enabled" | "disabled") {
            return Err(ApiError::validation(
                "`status` must be `enabled` or `disabled`.",
            ));
        }
    }
    let hook = state
        .store
        .update_webhook(
            auth.account_id(),
            id,
            WebhookPatch {
                url,
                events,
                status: body.0.status.clone(),
            },
        )
        .await?;
    audit(
        &state,
        &auth,
        "webhook.updated",
        hook.id,
        json!({ "endpoint": hook.url, "events": hook.events, "status": hook.status }),
    )
    .await?;
    Ok(Json(views::object_ref("webhook", hook.id)))
}

async fn delete(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Webhooks)?;
    let hook = state.store.account_webhook(auth.account_id(), id).await?;
    state.store.delete_webhook(auth.account_id(), id).await?;
    audit(
        &state,
        &auth,
        "webhook.deleted",
        id,
        json!({ "endpoint": hook.url }),
    )
    .await?;
    Ok(Json(views::deleted("webhook", id)))
}
