//! `/admin/*`: operator endpoints guarded by `ADMIN_API_KEY` (header
//! `X-Admin-Key`, or `Authorization: Bearer <key>`). Review paused accounts,
//! pause/resume, change tier or plan, read and acknowledge alerts, run the
//! billing flush.

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mail_core::account::{AccountTier, Actor};
use mail_core::store::AuditRecord;
use mail_core::{reputation, AbusePolicy};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::billing::meter;
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/accounts", get(list_accounts))
        .route("/admin/accounts/{id}", get(account_detail))
        .route("/admin/accounts/{id}/pause", post(pause))
        .route("/admin/accounts/{id}/unpause", post(unpause))
        .route("/admin/accounts/{id}/tier", post(set_tier))
        .route("/admin/accounts/{id}/plan", post(set_plan))
        .route("/admin/alerts", get(alerts))
        .route("/admin/alerts/{id}/ack", post(ack_alert))
        .route("/admin/billing/flush", post(flush))
        .route("/admin/policy", get(policy))
}

/// Operator principal: proves knowledge of `ADMIN_API_KEY`.
pub struct AdminAuth;

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl FromRequestParts<AppState> for AdminAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let Some(expected) = &state.admin_key else {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "admin_not_configured",
                "ADMIN_API_KEY is not set on this server.",
            ));
        };
        let presented = parts
            .headers
            .get("x-admin-key")
            .or_else(|| parts.headers.get(axum::http::header::AUTHORIZATION))
            .and_then(|v| v.to_str().ok())
            .map(|v| v.strip_prefix("Bearer ").unwrap_or(v).trim())
            .unwrap_or("");
        if constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
            Ok(AdminAuth)
        } else {
            Err(ApiError::unauthorized("Admin key is missing or wrong."))
        }
    }
}

fn operator() -> Actor {
    Actor {
        kind: "system",
        id: "operator".into(),
        label: Some("admin API".into()),
    }
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    status: Option<String>,
    limit: Option<i64>,
}

async fn list_accounts(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let status = q.status.unwrap_or_else(|| "paused".into());
    let accounts = state
        .store
        .list_accounts_by_status(&status, q.limit.unwrap_or(50).clamp(1, 500))
        .await?;
    Ok(Json(views::list(
        accounts.iter().map(views::account).collect(),
        false,
    )))
}

async fn account_detail(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let account = state.store.account_by_id(id).await?;
    let policy = AbusePolicy::load(&state.store).await;
    let stats = state.store.reputation(id, policy.window_hours).await?;
    let limits = mail_core::policy::effective_limits(&state.store, id).await?;
    let (today, month) = state.store.usage_today_and_month(id).await?;
    let billing = state.store.billing_customer(id).await?;
    Ok(Json(json!({
        "account": views::account(&account),
        "limits": limits,
        "usage": { "today": today, "month": month },
        "reputation": {
            "window_hours": policy.window_hours,
            "total": stats.total,
            "bounced": stats.bounced,
            "complained": stats.complained,
            "bounce_rate": stats.bounce_rate(),
            "complaint_rate": stats.complaint_rate(),
            "breach": policy.breach(&stats),
        },
        "billing": billing,
        "verified_domains": state.store.verified_domain_names(id).await?,
        "members": state.store.member_emails(id).await?,
    })))
}

#[derive(Debug, Deserialize)]
struct Reason {
    reason: Option<String>,
}

async fn pause(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Path(id): Path<Uuid>,
    body: Option<Json<Reason>>,
) -> Result<Json<Value>, ApiError> {
    let reason = body
        .and_then(|b| b.0.reason)
        .unwrap_or_else(|| "paused by operator".into());
    let account = state
        .store
        .set_account_status_with_reason(id, "paused", Some(&reason))
        .await?;
    state
        .store
        .audit(AuditRecord {
            account_id: id,
            actor: &operator(),
            action: "account.paused",
            target_type: "account",
            target_id: Some(id.to_string()),
            detail: json!({ "reason": reason }),
        })
        .await?;
    reputation::emit_account_event(
        &state.store,
        id,
        "account.paused",
        json!({ "account_id": id, "status": "paused", "reason": reason }),
    )
    .await?;
    Ok(Json(views::account(&account)))
}

async fn unpause(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    reputation::resume_account(&state.store, id, &operator()).await?;
    Ok(Json(views::account(&state.store.account_by_id(id).await?)))
}

#[derive(Debug, Deserialize)]
struct TierBody {
    tier: String,
}

async fn set_tier(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Path(id): Path<Uuid>,
    body: Json<TierBody>,
) -> Result<Json<Value>, ApiError> {
    let tier = AccountTier::parse(&body.0.tier)
        .ok_or_else(|| ApiError::validation("`tier` must be sandbox, standard or trusted."))?;
    let before = state.store.account_by_id(id).await?;
    let account = state.store.set_account_tier(id, tier.as_str()).await?;
    state
        .store
        .audit(AuditRecord {
            account_id: id,
            actor: &operator(),
            action: "account.tier_changed",
            target_type: "account",
            target_id: Some(id.to_string()),
            detail: json!({ "from": before.tier, "to": tier.as_str() }),
        })
        .await?;
    Ok(Json(views::account(&account)))
}

#[derive(Debug, Deserialize)]
struct PlanBody {
    plan: String,
}

/// Manual plan override (comps, migrations). Billing webhooks still win later.
async fn set_plan(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Path(id): Path<Uuid>,
    body: Json<PlanBody>,
) -> Result<Json<Value>, ApiError> {
    let before = state.store.account_by_id(id).await?;
    let account = state.store.set_account_plan(id, &body.0.plan).await?;
    state
        .store
        .audit(AuditRecord {
            account_id: id,
            actor: &operator(),
            action: "account.plan_changed",
            target_type: "account",
            target_id: Some(id.to_string()),
            detail: json!({ "from": before.plan, "to": account.plan, "event": "admin" }),
        })
        .await?;
    Ok(Json(views::account(&account)))
}

#[derive(Debug, Deserialize)]
struct AlertQuery {
    limit: Option<i64>,
    open: Option<bool>,
}

async fn alerts(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Query(q): Query<AlertQuery>,
) -> Result<Json<Value>, ApiError> {
    let list = state
        .store
        .list_alerts(q.limit.unwrap_or(50).clamp(1, 500), q.open.unwrap_or(false))
        .await?;
    Ok(Json(json!({ "object": "list", "data": list })))
}

async fn ack_alert(
    State(state): State<AppState>,
    _admin: AdminAuth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    if state.store.acknowledge_alert(id).await? {
        Ok(Json(json!({ "id": id, "acknowledged": true })))
    } else {
        Err(ApiError::not_found())
    }
}

async fn flush(State(state): State<AppState>, _admin: AdminAuth) -> Result<Json<Value>, ApiError> {
    let report = meter::flush(&state.store, state.dodo.as_deref()).await;
    Ok(Json(json!(report)))
}

async fn policy(State(state): State<AppState>, _admin: AdminAuth) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "abuse": state.cfg.abuse,
        "url_blocklist_zone": state.cfg.url_blocklist_zone,
        "upgrade_url": state.cfg.upgrade_url,
        "plans": state.store.list_plans(false).await?,
    })))
}
