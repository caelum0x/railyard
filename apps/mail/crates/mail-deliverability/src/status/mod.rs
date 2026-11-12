//! Public delivery record: `GET /status` (HTML) and `GET /status.json`.
//! Aggregated across all accounts over 30 days; never per-customer data or
//! addresses. Auth/blocklist rows are limited to our own configured domains
//! and sending IPs. Cached for `DLV_STATUS_CACHE_SECS`.

mod html;

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use sqlx::{PgPool, Row};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use crate::error::Result;
use crate::state::AppState;
use crate::stats::{self, Counts};

pub const WINDOW_DAYS: i64 = 30;

#[derive(Debug, Clone, Serialize)]
pub struct Rates {
    pub delivery_rate: f64,
    pub bounce_rate: f64,
    pub complaint_rate: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Daily {
    pub date: String,
    pub total: i64,
    pub delivered: i64,
    pub bounced: i64,
    pub complained: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlocklistRow {
    pub target: String,
    pub kind: String,
    pub list: String,
    pub verdict: String,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthRow {
    pub subject: String,
    pub check: String,
    pub status: String,
    pub detail: String,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub generated_at: String,
    pub window_days: i64,
    pub volume: Counts,
    pub enough_volume: bool,
    pub min_volume: i64,
    pub rates: Option<Rates>,
    pub median_accept_seconds: Option<f64>,
    pub daily: Vec<Daily>,
    pub blocklists: Vec<BlocklistRow>,
    pub auth: Vec<AuthRow>,
    pub notes: Vec<String>,
}

fn ts(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_else(|_| "unknown".into())
}

async fn median_accept(pool: &PgPool) -> Result<Option<f64>> {
    let row = sqlx::query(
        "SELECT percentile_cont(0.5) WITHIN GROUP (
             ORDER BY extract(epoch FROM d.created_at - greatest(e.created_at, coalesce(e.scheduled_at, e.created_at)))::float8
         ) AS median
         FROM mail_deliveries d JOIN mail_emails e ON e.id = d.email_id
         WHERE d.outcome = 'delivered' AND d.created_at >= now() - make_interval(days => $1)",
    )
    .bind(WINDOW_DAYS as i32)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get::<Option<f64>, _>("median")?)
}

async fn daily(pool: &PgPool) -> Result<Vec<Daily>> {
    let sql = format!(
        "SELECT (date_trunc('day', e.created_at))::date AS day, {} FROM mail_emails e
         WHERE e.created_at >= now() - make_interval(days => $1) GROUP BY 1 ORDER BY 1",
        stats::EMAIL_COUNTS
    );
    let rows = sqlx::query(&sql).bind(WINDOW_DAYS as i32).fetch_all(pool).await?;
    rows.iter()
        .map(|r| {
            let day: time::Date = r.try_get("day")?;
            Ok(Daily {
                date: day.to_string(),
                total: r.try_get("total")?,
                delivered: r.try_get("delivered")?,
                bounced: r.try_get("bounced")?,
                complained: r.try_get("complained")?,
            })
        })
        .collect()
}

async fn blocklists(state: &AppState) -> Result<Vec<BlocklistRow>> {
    let rows = sqlx::query(
        "SELECT DISTINCT ON (target, list_name) target, target_kind, list_name, verdict, checked_at
         FROM dlv_blocklist_results ORDER BY target, list_name, checked_at DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    let ips: Vec<String> = state.cfg.sending_ips.iter().map(|i| i.to_string()).collect();
    let mut out = Vec::new();
    for r in rows {
        let target: String = r.try_get("target")?;
        if !ips.contains(&target) && !state.cfg.domains.contains(&target) {
            continue;
        }
        out.push(BlocklistRow {
            target,
            kind: r.try_get("target_kind")?,
            list: r.try_get("list_name")?,
            verdict: r.try_get("verdict")?,
            checked_at: ts(r.try_get("checked_at")?),
        });
    }
    Ok(out)
}

async fn auth(state: &AppState) -> Result<Vec<AuthRow>> {
    let rows = sqlx::query(
        "SELECT DISTINCT ON (subject, check_name) subject, check_name, status, detail, checked_at
         FROM dlv_auth_results ORDER BY subject, check_name, checked_at DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    let ips: Vec<String> = state.cfg.sending_ips.iter().map(|i| i.to_string()).collect();
    let mut out = Vec::new();
    for r in rows {
        let subject: String = r.try_get("subject")?;
        if !ips.contains(&subject) && !state.cfg.domains.contains(&subject) {
            continue;
        }
        out.push(AuthRow {
            subject,
            check: r.try_get("check_name")?,
            status: r.try_get("status")?,
            detail: r.try_get("detail")?,
            checked_at: ts(r.try_get("checked_at")?),
        });
    }
    Ok(out)
}

/// Build the report from the database (uncached).
pub async fn build(state: &AppState) -> Result<Report> {
    let pool = &state.pool;
    let volume = stats::overall(pool, (WINDOW_DAYS * 86_400) as f64).await?;
    let enough = volume.total >= state.cfg.status_min_volume;
    let rates = match (enough, volume.delivery_rate(), volume.bounce_rate(), volume.complaint_rate()) {
        (true, Some(d), Some(b), Some(c)) => Some(Rates {
            delivery_rate: d,
            bounce_rate: b,
            complaint_rate: c,
        }),
        _ => None,
    };
    let mut notes = vec![
        "Aggregated across every account. No per-customer data or addresses are shown.".to_string(),
        format!("Blocklist and DNS checks use resolver: {}.", state.dns.description),
    ];
    if !enough {
        notes.push(format!(
            "Too little volume to publish rates: {} messages in {WINDOW_DAYS} days. Rates appear from {} messages.",
            volume.total, state.cfg.status_min_volume
        ));
    }
    Ok(Report {
        generated_at: ts(OffsetDateTime::now_utc()),
        window_days: WINDOW_DAYS,
        enough_volume: enough,
        min_volume: state.cfg.status_min_volume,
        rates,
        median_accept_seconds: median_accept(pool).await?,
        daily: daily(pool).await?,
        blocklists: blocklists(state).await?,
        auth: auth(state).await?,
        volume,
        notes,
    })
}

async fn report(state: &AppState) -> Result<Arc<Report>> {
    if let Some(r) = state.cached_report() {
        return Ok(r);
    }
    let r = Arc::new(build(state).await?);
    state.cache_report(r.clone());
    Ok(r)
}

fn unavailable(e: &crate::error::DlvError) -> Response {
    tracing::error!(error = %e, "status page unavailable");
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "Delivery record temporarily unavailable.",
    )
        .into_response()
}

async fn status_html(State(state): State<AppState>) -> Response {
    match report(&state).await {
        Ok(r) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "public, max-age=60"),
            ],
            html::render(&r),
        )
            .into_response(),
        Err(e) => unavailable(&e),
    }
}

async fn status_json(State(state): State<AppState>) -> Response {
    match report(&state).await {
        Ok(r) => (
            [(header::CACHE_CONTROL, "public, max-age=60")],
            Json(serde_json::to_value(&*r).unwrap_or_default()),
        )
            .into_response(),
        Err(e) => unavailable(&e),
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/status", get(status_html))
        .route("/status.json", get(status_json))
        .with_state(state)
}
