//! `/domains`: register a sending domain (generates its DKIM key and the DNS
//! records to publish), list/get/update/delete, and real DNS verification.
//! A name can be held `verified` by one account only.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mail_core::address::validate_domain;
use mail_core::store::{AuditRecord, NewDomainRow};
use mail_core::{dkim, dns, CoreError};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::{Auth, Capability};
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/domains", post(create).get(list))
        .route("/domains/{id}", get(get_one).patch(update).delete(delete))
        .route("/domains/{id}/verify", post(verify))
}

#[derive(Debug, Deserialize)]
struct CreateDomain {
    name: Option<String>,
    region: Option<String>,
    return_path: Option<String>,
    #[serde(default)]
    open_tracking: bool,
    #[serde(default)]
    click_tracking: bool,
}

fn validate_label(label: &str, field: &str) -> Result<(), ApiError> {
    let ok = !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation(format!(
            "`{field}` must be a single DNS label"
        )))
    }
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
            target_type: "domain",
            target_id: Some(id.to_string()),
            detail,
        })
        .await?;
    Ok(())
}

async fn create(
    State(state): State<AppState>,
    auth: Auth,
    body: Json<CreateDomain>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    auth.require(Capability::Manage)?;
    let name = body
        .0
        .name
        .as_deref()
        .map(|s| s.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::missing_field("`name` is required."))?;
    validate_domain(&name).map_err(ApiError::from)?;
    let return_path = body
        .0
        .return_path
        .clone()
        .unwrap_or_else(|| "send".into())
        .to_ascii_lowercase();
    validate_label(&return_path, "return_path")?;
    let region = body
        .0
        .region
        .clone()
        .unwrap_or_else(|| "eu-frankfurt-1".into());

    let keys = dkim::generate_keypair()?;
    let selector = state.cfg.dkim_selector.clone();
    let records = dns::initial_records(&state.cfg, &return_path, &selector, &keys.public_key_b64);
    let domain = state
        .store
        .insert_domain(NewDomainRow {
            account_id: auth.account_id(),
            name: &name,
            region: &region,
            return_path: &return_path,
            dkim_selector: &selector,
            private_key_pem: &keys.private_key_pem,
            public_key_b64: &keys.public_key_b64,
            open_tracking: body.0.open_tracking,
            click_tracking: body.0.click_tracking,
            records: &records,
        })
        .await?;
    tracing::info!(domain = %domain.name, id = %domain.id, account = %domain.account_id, "domain created");
    audit(
        &state,
        &auth,
        "domain.created",
        domain.id,
        json!({ "name": domain.name }),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(views::domain_full(&domain))))
}

async fn list(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let domains = state.store.list_domains(auth.account_id()).await?;
    Ok(Json(views::list(
        domains.iter().map(views::domain_summary).collect(),
        false,
    )))
}

async fn get_one(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let domain = state.store.account_domain(auth.account_id(), id).await?;
    Ok(Json(views::domain_full(&domain)))
}

#[derive(Debug, Deserialize)]
struct UpdateDomain {
    open_tracking: Option<bool>,
    click_tracking: Option<bool>,
}

async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
    body: Json<UpdateDomain>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let domain = state
        .store
        .update_domain_tracking(
            auth.account_id(),
            id,
            body.0.open_tracking,
            body.0.click_tracking,
        )
        .await?;
    audit(
        &state,
        &auth,
        "domain.updated",
        domain.id,
        json!({ "open_tracking": domain.open_tracking, "click_tracking": domain.click_tracking }),
    )
    .await?;
    Ok(Json(views::object_ref("domain", domain.id)))
}

async fn delete(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let domain = state.store.account_domain(auth.account_id(), id).await?;
    state.store.delete_domain(auth.account_id(), id).await?;
    audit(
        &state,
        &auth,
        "domain.deleted",
        id,
        json!({ "name": domain.name }),
    )
    .await?;
    Ok(Json(views::deleted("domain", id)))
}

/// Real DNS lookups; the result is persisted and visible on `GET /domains/{id}`.
async fn verify(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let domain = state.store.account_domain(auth.account_id(), id).await?;
    let outcome = dns::verify_domain(&domain).await.map_err(|e| match e {
        CoreError::Dns(m) => ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "dns_lookup_failed", m),
        other => ApiError::from(other),
    })?;
    let updated = state
        .store
        .update_domain_verification(id, &outcome.status, &outcome.records)
        .await?;
    tracing::info!(domain = %updated.name, status = %updated.status, "domain verification ran");
    audit(
        &state,
        &auth,
        "domain.verified",
        id,
        json!({ "name": updated.name, "status": updated.status }),
    )
    .await?;
    Ok(Json(views::object_ref("domain", updated.id)))
}
