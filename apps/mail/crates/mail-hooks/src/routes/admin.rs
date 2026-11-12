//! Project administration: `/hooks/projects...`, Bearer `sk_` full-access key.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::core_adapter::{authenticate_admin, validate_from};
use crate::error::{HookError, Result};
use crate::payload::{ActionType, HookPayload};
use crate::projects::{self, NewProject, Project, ProjectPatch, Templates};
use crate::render;
use crate::signature;
use crate::HookState;

fn view(p: &Project) -> Value {
    json!({
        "object": "hook_project",
        "id": p.id,
        "slug": p.slug,
        "name": p.name,
        "app_name": p.app_name,
        "from": p.from_address,
        "site_url": p.site_url,
        "hook_secret": p.hook_secret,
        "endpoint_path": format!("/hooks/supabase/{}", p.slug),
        "templates": p.templates.0,
        "created_at": mail_core::timefmt::rfc3339(p.created_at),
        "updated_at": mail_core::timefmt::rfc3339(p.updated_at),
    })
}

#[derive(Debug, Deserialize)]
pub struct CreateBody {
    pub slug: Option<String>,
    pub name: String,
    pub from: String,
    pub app_name: String,
    pub hook_secret: Option<String>,
    pub site_url: Option<String>,
    #[serde(default)]
    pub templates: Templates,
}

fn validate_slug(slug: &str) -> Result<String> {
    let s = slug.trim().to_ascii_lowercase();
    let ok = (1..=64).contains(&s.len())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(s)
    } else {
        Err(HookError::Unprocessable(
            "`slug` must be 1-64 characters: letters, digits, `-` or `_`".into(),
        ))
    }
}

fn validate_site_url(site_url: Option<String>) -> Result<Option<String>> {
    match site_url.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.starts_with("https://") || s.starts_with("http://") => Ok(Some(s)),
        Some(_) => Err(HookError::Unprocessable("`site_url` must start with http:// or https://".into())),
    }
}

fn validate_templates(t: &Templates) -> Result<()> {
    for (k, v) in t {
        if !v.is_object() {
            return Err(HookError::Unprocessable(format!(
                "`templates.{k}` must be an object with optional subject/html/text"
            )));
        }
    }
    Ok(())
}

fn validate_secret(secret: Option<String>) -> Result<String> {
    match secret.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        None => Ok(signature::generate_secret()),
        Some(s) => {
            signature::decode_secret(&s)
                .map_err(|_| HookError::Unprocessable("`hook_secret` must be `v1,whsec_<base64>`".into()))?;
            Ok(if s.starts_with("v1,") { s } else { format!("v1,{s}") })
        }
    }
}

pub async fn create(
    State(state): State<HookState>,
    headers: HeaderMap,
    Json(body): Json<CreateBody>,
) -> Result<(StatusCode, Json<Value>)> {
    let admin = authenticate_admin(&state.store, &headers).await?;
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(HookError::Unprocessable("`name` is required".into()));
    }
    let app_name = body.app_name.trim().to_string();
    if app_name.is_empty() {
        return Err(HookError::Unprocessable("`app_name` is required".into()));
    }
    let slug = validate_slug(body.slug.as_deref().unwrap_or(&name))?;
    let from = validate_from(&body.from)?;
    let site_url = validate_site_url(body.site_url)?;
    validate_templates(&body.templates)?;
    let secret = validate_secret(body.hook_secret)?;
    let project = projects::insert(
        &state.pool,
        NewProject {
            account_id: admin.account_id,
            slug: &slug,
            name: &name,
            hook_secret: &secret,
            from_address: &from,
            app_name: &app_name,
            site_url: site_url.as_deref(),
            templates: &body.templates,
            api_key_id: Some(admin.api_key_id),
        },
    )
    .await?;
    tracing::info!(project = %project.slug, by = %admin.name, "hook project created");
    Ok((StatusCode::CREATED, Json(view(&project))))
}

pub async fn list(State(state): State<HookState>, headers: HeaderMap) -> Result<Json<Value>> {
    let admin = authenticate_admin(&state.store, &headers).await?;
    let data: Vec<Value> = projects::list(&state.pool, admin.account_id)
        .await?
        .iter()
        .map(view)
        .collect();
    Ok(Json(json!({ "object": "list", "data": data })))
}

pub async fn get_one(
    State(state): State<HookState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let admin = authenticate_admin(&state.store, &headers).await?;
    Ok(Json(view(
        &projects::by_id(&state.pool, admin.account_id, id).await?,
    )))
}

#[derive(Debug, Deserialize, Default)]
pub struct PatchBody {
    pub name: Option<String>,
    pub from: Option<String>,
    pub app_name: Option<String>,
    pub hook_secret: Option<String>,
    /// `null` clears the override; omitted leaves it alone.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub site_url: Option<Option<String>>,
    pub templates: Option<Templates>,
}

fn deserialize_double_option<'de, D>(d: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(d).map(Some)
}

pub async fn update(
    State(state): State<HookState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<PatchBody>,
) -> Result<Json<Value>> {
    let admin = authenticate_admin(&state.store, &headers).await?;
    if let Some(t) = &body.templates {
        validate_templates(t)?;
    }
    let patch = ProjectPatch {
        name: body.name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        hook_secret: match body.hook_secret {
            Some(s) => Some(validate_secret(Some(s))?),
            None => None,
        },
        from_address: match body.from {
            Some(f) => Some(validate_from(&f)?),
            None => None,
        },
        app_name: body.app_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        site_url: match body.site_url {
            Some(v) => Some(validate_site_url(v)?),
            None => None,
        },
        templates: body.templates,
    };
    Ok(Json(view(
        &projects::update(&state.pool, admin.account_id, id, patch).await?,
    )))
}

pub async fn delete(
    State(state): State<HookState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let admin = authenticate_admin(&state.store, &headers).await?;
    projects::delete(&state.pool, admin.account_id, id).await?;
    Ok(Json(json!({ "object": "hook_project", "id": id, "deleted": true })))
}

#[derive(Debug, Deserialize)]
pub struct DeliveriesQuery {
    pub limit: Option<i64>,
}

pub async fn deliveries(
    State(state): State<HookState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<DeliveriesQuery>,
) -> Result<Json<Value>> {
    let admin = authenticate_admin(&state.store, &headers).await?;
    let project = projects::by_id(&state.pool, admin.account_id, id).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let rows = projects::list_deliveries(&state.pool, project.id, limit).await?;
    Ok(Json(json!({ "object": "list", "data": rows })))
}

/// Render a template with sample data without sending anything.
pub async fn preview(
    State(state): State<HookState>,
    headers: HeaderMap,
    Path((id, action_type)): Path<(Uuid, String)>,
) -> Result<Json<Value>> {
    let admin = authenticate_admin(&state.store, &headers).await?;
    let project = projects::by_id(&state.pool, admin.account_id, id).await?;
    let payload: HookPayload = serde_json::from_value(json!({
        "user": { "id": "00000000-0000-0000-0000-000000000000", "email": "user@example.com",
                  "new_email": "new@example.com" },
        "email_data": {
            "token": "123456", "token_hash": "sample-token-hash", "redirect_to": "https://example.com/welcome",
            "email_action_type": action_type, "site_url": project.site_url.clone().unwrap_or_else(|| "https://project-ref.supabase.co".into()),
            "token_new": "654321", "token_hash_new": "sample-token-hash-new", "old_email": "", "provider": "", "factor_type": ""
        }
    }))
    .map_err(|e| HookError::BadRequest(e.to_string()))?;
    let planned = render::plan(&project, &payload)?;
    let messages: Vec<Value> = planned
        .into_iter()
        .map(|p| {
            json!({ "to": p.recipient, "subject": p.email.subject, "html": p.email.html, "text": p.email.text })
        })
        .collect();
    Ok(Json(json!({
        "email_action_type": action_type,
        "known": ActionType::parse(&action_type) != ActionType::Unknown,
        "messages": messages,
    })))
}
