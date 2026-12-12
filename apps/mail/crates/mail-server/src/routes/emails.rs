//! `/emails`: send, batch, list (`?test=` filter), get, reschedule, cancel,
//! the event history `GET /emails/{id}/events`, the webhook delivery log
//! `GET /emails/{id}/webhook-deliveries`, and the feedback extension
//! `POST /emails/{id}/events`. Everything is scoped to the caller's account.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use mail_core::enqueue::SendRequest;
use mail_core::store::IdempotencyHit;
use mail_core::timefmt::parse_scheduled_at;
use mail_core::{enqueue, CoreConfig, InboundDetail, InboundEventKind};
use mail_types::SenderApprover;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::{Auth, Capability};
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/emails", post(send).get(list))
        .route("/emails/batch", post(send_batch))
        .route("/emails/{id}", get(get_one).patch(reschedule))
        .route("/emails/{id}/cancel", post(cancel))
        .route("/emails/{id}/events", post(report_event).get(list_events))
        .route("/emails/{id}/webhook-deliveries", get(webhook_deliveries))
}

/// Rows returned by the per-email logs; an email fires a handful of events.
const LOG_LIMIT: i64 = 200;

fn parse_json<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body)
        .map_err(|e| ApiError::bad_request(format!("Invalid JSON body: {e}")))
}

fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(raw) = headers.get("idempotency-key") else {
        return Ok(None);
    };
    let key = raw.to_str().map_err(|_| invalid_idempotency_key())?;
    if key.is_empty() || key.len() > 256 {
        return Err(invalid_idempotency_key());
    }
    Ok(Some(key.to_string()))
}

fn invalid_idempotency_key() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "invalid_idempotency_key",
        "Idempotency keys, if present, must have between 1 and 256 characters.",
    )
}

fn body_hash(body: &Bytes) -> String {
    Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Shared idempotency wrapper: replay, reject a changed body, or run `send`.
async fn with_idempotency<F, Fut>(
    state: &AppState,
    auth: &Auth,
    headers: &HeaderMap,
    body: &Bytes,
    send: F,
) -> Result<Value, ApiError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Value, ApiError>>,
{
    let Some(key) = idempotency_key(headers)? else {
        return send().await;
    };
    let hash = body_hash(body);
    let scope = auth.idempotency_scope();
    match state.store.idempotency_lookup(scope, &key, &hash).await? {
        Some(IdempotencyHit::Replay(response)) => Ok(response),
        Some(IdempotencyHit::Mismatch) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "invalid_idempotent_request",
            "This idempotency key has been used with this HTTP method and endpoint within the last 24 hours, but the request body was modified and doesn't match the original request.",
        )),
        None => {
            let response = send().await?;
            state
                .store
                .idempotency_store(auth.account_id(), scope, &key, &hash, &response)
                .await?;
            Ok(response)
        }
    }
}

async fn send(
    State(state): State<AppState>,
    auth: Auth,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Send)?;
    let req: SendRequest = parse_json(&body)?;
    let approver = state.oci.as_ref().map(|o| o.as_ref() as &dyn SenderApprover);
    let response = with_idempotency(&state, &auth, &headers, &body, || async {
        let email =
            enqueue::enqueue(&state.store, &state.cfg, &auth.caller(), req, approver).await?;
        tracing::info!(email = %email.id, account = %email.account_id, test = email.test, status = %email.status, "email enqueued");
        Ok(json!({ "id": email.id }))
    })
    .await?;
    Ok(Json(response))
}

async fn send_batch(
    State(state): State<AppState>,
    auth: Auth,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Send)?;
    let items: Vec<SendRequest> = parse_json(&body)?;
    if items.is_empty() || items.len() > CoreConfig::MAX_BATCH {
        return Err(ApiError::validation(format!(
            "A batch must contain between 1 and {} emails.",
            CoreConfig::MAX_BATCH
        )));
    }
    if items.iter().any(|i| !i.attachments.is_empty()) {
        return Err(ApiError::validation(
            "Attachments are not supported in batch sends.",
        ));
    }
    let approver = state.oci.as_ref().map(|o| o.as_ref() as &dyn SenderApprover);
    let response = with_idempotency(&state, &auth, &headers, &body, || async {
        // Validate every item before enqueueing any, so a bad entry fails the
        // whole batch instead of half-sending it.
        let caller = auth.caller();
        for item in &items {
            enqueue::validate(item.clone(), &caller)?;
        }
        let mut ids = Vec::with_capacity(items.len());
        for item in items {
            let email =
                enqueue::enqueue(&state.store, &state.cfg, &caller, item, approver).await?;
            ids.push(json!({ "id": email.id }));
        }
        Ok(json!({ "data": ids }))
    })
    .await?;
    Ok(Json(response))
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    limit: Option<i64>,
    after: Option<Uuid>,
    before: Option<Uuid>,
    /// `true` = only `sk_test_` sends, `false` = only live sends.
    test: Option<String>,
}

fn parse_test_filter(raw: Option<&str>) -> Result<Option<bool>, ApiError> {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        None | Some("") => Ok(None),
        Some("true" | "1") => Ok(Some(true)),
        Some("false" | "0") => Ok(Some(false)),
        Some(_) => Err(ApiError::validation("`test` must be `true` or `false`.")),
    }
}

async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    if q.after.is_some() && q.before.is_some() {
        return Err(ApiError::validation(
            "Use either `after` or `before`, not both.",
        ));
    }
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let test = parse_test_filter(q.test.as_deref())?;
    let page = state
        .store
        .list_emails(auth.account_id(), limit, q.after, q.before, test)
        .await?;
    let data = page.data.iter().map(views::email_summary).collect();
    Ok(Json(views::list(data, page.has_more)))
}

/// Status history of one email, oldest first: every `email.*` event with
/// its timestamp and a one-line detail.
async fn list_events(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    // Ownership first: a foreign id is a 404, never an empty list.
    state.store.account_email(auth.account_id(), id).await?;
    let events = state
        .store
        .list_account_events(auth.account_id(), id)
        .await?;
    Ok(Json(views::list(
        events.iter().map(views::email_event).collect(),
        false,
    )))
}

/// Every webhook delivery attempted for this email's events, newest first.
async fn webhook_deliveries(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    state.store.account_email(auth.account_id(), id).await?;
    let rows = state
        .store
        .webhook_deliveries_for_email(auth.account_id(), id, LOG_LIMIT)
        .await?;
    Ok(Json(views::list(
        rows.iter().map(views::webhook_delivery).collect(),
        false,
    )))
}

async fn get_one(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    if !auth.allows(Capability::Read) {
        auth.require(Capability::Send)?;
    }
    let email = state.store.account_email(auth.account_id(), id).await?;
    Ok(Json(views::email_full(&email)))
}

#[derive(Debug, Deserialize)]
struct Reschedule {
    scheduled_at: Option<String>,
}

async fn reschedule(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Send)?;
    let req: Reschedule = parse_json(&body)?;
    let raw = req
        .scheduled_at
        .ok_or_else(|| ApiError::missing_field("`scheduled_at` is required."))?;
    let at = parse_scheduled_at(&raw)?;
    let email = state
        .store
        .reschedule_email(auth.account_id(), id, at)
        .await?;
    Ok(Json(views::object_ref("email", email.id)))
}

async fn cancel(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Send)?;
    let email = state.store.cancel_email(auth.account_id(), id).await?;
    tracing::info!(email = %email.id, "email canceled");
    Ok(Json(views::object_ref("email", email.id)))
}

/// Extension for feedback processors: `{ "type": "bounced"|"complained"|"delivered",
/// "recipient"?: "...", "code"?: 550, "message"?: "..." }`.
#[derive(Debug, Deserialize)]
struct EventReport {
    #[serde(rename = "type")]
    kind: String,
    recipient: Option<String>,
    code: Option<u16>,
    message: Option<String>,
}

async fn report_event(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let req: EventReport = parse_json(&body)?;
    let kind = InboundEventKind::parse(&req.kind).ok_or_else(|| {
        ApiError::validation("`type` must be one of bounced, complained, delivered")
    })?;
    // Ownership check before the unscoped feedback path runs.
    state.store.account_email(auth.account_id(), id).await?;
    let detail = InboundDetail {
        recipient: req.recipient,
        code: req.code,
        message: req.message.unwrap_or_default(),
    };
    mail_core::record_inbound_event(state.store.pool(), id, kind, detail).await?;
    Ok(Json(views::object_ref("email", id)))
}
