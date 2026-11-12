//! `GET /usage?from=&to=` (daily counters + totals, read by the billing
//! agent) and `GET /audit-log?limit=&before=`.

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use time::macros::format_description;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::auth::{Auth, Capability};
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

/// Longest range one call may ask for.
const MAX_RANGE_DAYS: i64 = 366;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/usage", get(usage))
        .route("/audit-log", get(audit_log))
}

#[derive(Debug, Deserialize)]
struct UsageQuery {
    from: Option<String>,
    to: Option<String>,
}

fn parse_day(raw: Option<&str>, field: &str) -> Result<Option<Date>, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    Date::parse(raw, format_description!("[year]-[month]-[day]"))
        .map(Some)
        .map_err(|_| ApiError::validation(format!("`{field}` must be a date like 2026-11-13")))
}

/// Defaults: from the first of the current month, to today (UTC).
fn resolve_range(q: &UsageQuery) -> Result<(Date, Date), ApiError> {
    let today = OffsetDateTime::now_utc().date();
    let to = parse_day(q.to.as_deref(), "to")?.unwrap_or(today);
    let from = match parse_day(q.from.as_deref(), "from")? {
        Some(d) => d,
        None => to.replace_day(1).unwrap_or(to),
    };
    if from > to {
        return Err(ApiError::validation("`from` must not be after `to`."));
    }
    if (to - from).whole_days() > MAX_RANGE_DAYS {
        return Err(ApiError::validation(format!(
            "The range may span at most {MAX_RANGE_DAYS} days."
        )));
    }
    Ok((from, to))
}

async fn usage(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<UsageQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let (from, to) = resolve_range(&q)?;
    let account_id = auth.account_id();
    let days: Vec<Value> = state
        .store
        .usage_days(account_id, from, to)
        .await?
        .iter()
        .map(|d| {
            json!({
                "day": d.day.to_string(),
                "emails_sent": d.emails_sent,
                "emails_test": d.emails_test,
                "recipients": d.recipients,
            })
        })
        .collect();
    let totals = state.store.usage_totals(account_id, from, to).await?;
    Ok(Json(json!({
        "object": "usage",
        "account_id": account_id,
        "from": from.to_string(),
        "to": to.to_string(),
        "totals": {
            "emails_sent": totals.emails_sent,
            "emails_test": totals.emails_test,
            "recipients": totals.recipients,
        },
        "limits": auth.account.limits.0,
        "days": days,
    })))
}

#[derive(Debug, Deserialize)]
struct AuditQuery {
    limit: Option<i64>,
    before: Option<Uuid>,
}

async fn audit_log(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let page = state
        .store
        .list_audit(auth.account_id(), limit, q.before)
        .await?;
    Ok(Json(views::list(
        page.data.iter().map(views::audit_entry).collect(),
        page.has_more,
    )))
}
