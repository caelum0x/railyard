//! `/accounts`: create (the signed-in creator becomes owner), list mine, get,
//! update. Members and invitations live in `members.rs`.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use mail_core::store::AuditRecord;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::{Auth, Capability, UserAuth};
use crate::client_ip::ClientIp;
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

const MAX_NAME_LEN: usize = 100;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/accounts", axum::routing::post(create).get(list_mine))
        .route("/accounts/{id}", get(get_one).patch(update))
}

fn validate_name(raw: Option<&str>) -> Result<String, ApiError> {
    let name = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::missing_field("`name` is required."))?;
    if name.len() > MAX_NAME_LEN || name.chars().any(char::is_control) {
        return Err(ApiError::validation(format!(
            "`name` must be 1-{MAX_NAME_LEN} printable characters."
        )));
    }
    Ok(name.to_string())
}

#[derive(Debug, Deserialize)]
struct CreateAccount {
    name: Option<String>,
}

/// Signed-in users only: an API key already belongs to an account. This is
/// the signup step, so the abuse vetting (disposable address, per-IP and
/// per-domain throttles) runs here.
async fn create(
    State(state): State<AppState>,
    user: UserAuth,
    ip: ClientIp,
    body: Json<CreateAccount>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = validate_name(body.0.name.as_deref())?;
    mail_core::signup::vet(
        &state.store,
        &state.cfg.abuse,
        &user.email,
        &ip.0,
        &state.extra_disposable,
    )
    .await?;
    let account = state
        .store
        .create_account(&name, "free", &user.user_id, &user.email)
        .await?;
    tracing::info!(account = %account.id, owner = %user.email, ip = %ip.0, tier = %account.tier, "account created");
    state
        .store
        .audit(AuditRecord {
            account_id: account.id,
            actor: &user.actor(),
            action: "account.created",
            target_type: "account",
            target_id: Some(account.id.to_string()),
            detail: json!({ "name": account.name }),
        })
        .await?;
    let mut body = views::account(&account);
    if let Some(obj) = body.as_object_mut() {
        obj.insert("role".into(), Value::String("owner".into()));
    }
    Ok((StatusCode::CREATED, Json(body)))
}

/// Every account the signed-in user belongs to, with their role.
async fn list_mine(State(state): State<AppState>, user: UserAuth) -> Result<Json<Value>, ApiError> {
    let accounts = state.store.accounts_for_user(&user.user_id).await?;
    Ok(Json(views::list(
        accounts.iter().map(views::account_with_role).collect(),
        false,
    )))
}

/// The path id must be the caller's account (key's account, or `X-Account-Id`).
fn ensure_same_account(auth: &Auth, id: Uuid) -> Result<(), ApiError> {
    if auth.account_id() == id {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

async fn get_one(
    State(_state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    ensure_same_account(&auth, id)?;
    auth.require(Capability::Read)?;
    let mut body = views::account(&auth.account);
    if let (Some(obj), crate::auth::Principal::User { role, .. }) =
        (body.as_object_mut(), &auth.principal)
    {
        obj.insert("role".into(), Value::String(role.as_str().into()));
    }
    Ok(Json(body))
}

#[derive(Debug, Deserialize)]
struct UpdateAccount {
    name: Option<String>,
}

/// Plan, status and limits are operator-controlled (billing / abuse); the
/// API only renames.
async fn update(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
    body: Json<UpdateAccount>,
) -> Result<Json<Value>, ApiError> {
    ensure_same_account(&auth, id)?;
    auth.require(Capability::Manage)?;
    let name = validate_name(body.0.name.as_deref())?;
    let account = state.store.rename_account(id, &name).await?;
    state
        .store
        .audit(AuditRecord {
            account_id: id,
            actor: &auth.actor(),
            action: "account.updated",
            target_type: "account",
            target_id: Some(id.to_string()),
            detail: json!({ "name": account.name }),
        })
        .await?;
    Ok(Json(views::account(&account)))
}
