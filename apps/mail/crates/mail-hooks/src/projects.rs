//! `hook_projects` / `hook_deliveries` storage. Admin reads and writes are
//! scoped to the caller's account; the public hook looks projects up by slug.

use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{HookError, Result};

/// A custom template for one `email_action_type`. Every field is optional;
/// missing ones fall back to the built-in copy.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TemplateOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

pub type Templates = serde_json::Map<String, serde_json::Value>;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Project {
    pub id: Uuid,
    pub account_id: Uuid,
    pub slug: String,
    pub name: String,
    pub hook_secret: String,
    pub from_address: String,
    pub app_name: String,
    pub site_url: Option<String>,
    pub templates: Json<Templates>,
    pub api_key_id: Option<Uuid>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

impl Project {
    /// The override for `action_type`, if the project has one.
    pub fn template_for(&self, action_type: &str) -> Option<TemplateOverride> {
        self.templates
            .0
            .get(action_type)
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
    }
}

pub struct NewProject<'a> {
    pub account_id: Uuid,
    pub slug: &'a str,
    pub name: &'a str,
    pub hook_secret: &'a str,
    pub from_address: &'a str,
    pub app_name: &'a str,
    pub site_url: Option<&'a str>,
    pub templates: &'a Templates,
    pub api_key_id: Option<Uuid>,
}

#[derive(Debug, Default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub hook_secret: Option<String>,
    pub from_address: Option<String>,
    pub app_name: Option<String>,
    /// `Some(None)` clears the override.
    pub site_url: Option<Option<String>>,
    pub templates: Option<Templates>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Delivery {
    pub id: Uuid,
    pub project_id: Uuid,
    pub webhook_id: String,
    pub action_type: String,
    pub recipients: Vec<String>,
    pub email_ids: Vec<String>,
    pub status: String,
    pub error: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// Inputs for one `hook_deliveries` row.
pub struct DeliveryRecord<'a> {
    pub project_id: Uuid,
    pub webhook_id: &'a str,
    pub action_type: &'a str,
    pub recipients: &'a [String],
    pub email_ids: &'a [String],
    pub status: &'a str,
    pub error: Option<&'a str>,
}

const COLS: &str = "id, account_id, slug, name, hook_secret, from_address, app_name, site_url, templates, api_key_id, created_at, updated_at";
const DELIVERY_COLS: &str =
    "id, project_id, webhook_id, action_type, recipients, email_ids, status, error, created_at";

/// Apply the idempotent schema in `migrations/`.
pub async fn migrate(pool: &PgPool) -> Result<()> {
    sqlx::raw_sql(include_str!("../migrations/0001_hook_projects.sql"))
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn insert(pool: &PgPool, p: NewProject<'_>) -> Result<Project> {
    let sql = format!(
        "INSERT INTO hook_projects (id, account_id, slug, name, hook_secret, from_address, app_name, site_url, templates, api_key_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING {COLS}"
    );
    sqlx::query_as::<_, Project>(&sql)
        .bind(Uuid::new_v4())
        .bind(p.account_id)
        .bind(p.slug)
        .bind(p.name)
        .bind(p.hook_secret)
        .bind(p.from_address)
        .bind(p.app_name)
        .bind(p.site_url)
        .bind(Json(p.templates))
        .bind(p.api_key_id)
        .fetch_one(pool)
        .await
        .map_err(|e| match &e {
            sqlx::Error::Database(db) if db.is_unique_violation() => {
                HookError::Conflict(format!("A hook project with slug `{}` already exists.", p.slug))
            }
            _ => e.into(),
        })
}

/// Public lookup for the hook endpoint (slugs are globally unique).
pub async fn by_slug(pool: &PgPool, slug: &str) -> Result<Option<Project>> {
    let sql = format!("SELECT {COLS} FROM hook_projects WHERE slug = $1");
    Ok(sqlx::query_as::<_, Project>(&sql)
        .bind(slug)
        .fetch_optional(pool)
        .await?)
}

pub async fn by_id(pool: &PgPool, account_id: Uuid, id: Uuid) -> Result<Project> {
    let sql = format!("SELECT {COLS} FROM hook_projects WHERE account_id = $1 AND id = $2");
    Ok(sqlx::query_as::<_, Project>(&sql)
        .bind(account_id)
        .bind(id)
        .fetch_one(pool)
        .await?)
}

pub async fn list(pool: &PgPool, account_id: Uuid) -> Result<Vec<Project>> {
    let sql = format!("SELECT {COLS} FROM hook_projects WHERE account_id = $1 ORDER BY created_at DESC");
    Ok(sqlx::query_as::<_, Project>(&sql)
        .bind(account_id)
        .fetch_all(pool)
        .await?)
}

pub async fn update(pool: &PgPool, account_id: Uuid, id: Uuid, patch: ProjectPatch) -> Result<Project> {
    let (clear_site, site) = match &patch.site_url {
        Some(None) => (true, None),
        Some(Some(s)) => (false, Some(s.clone())),
        None => (false, None),
    };
    let sql = format!(
        "UPDATE hook_projects SET
            name = COALESCE($3, name),
            hook_secret = COALESCE($4, hook_secret),
            from_address = COALESCE($5, from_address),
            app_name = COALESCE($6, app_name),
            site_url = CASE WHEN $7 THEN NULL ELSE COALESCE($8, site_url) END,
            templates = COALESCE($9, templates),
            updated_at = now()
         WHERE account_id = $1 AND id = $2 RETURNING {COLS}"
    );
    Ok(sqlx::query_as::<_, Project>(&sql)
        .bind(account_id)
        .bind(id)
        .bind(patch.name)
        .bind(patch.hook_secret)
        .bind(patch.from_address)
        .bind(patch.app_name)
        .bind(clear_site)
        .bind(site)
        .bind(patch.templates.map(Json))
        .fetch_one(pool)
        .await?)
}

pub async fn delete(pool: &PgPool, account_id: Uuid, id: Uuid) -> Result<()> {
    let done = sqlx::query("DELETE FROM hook_projects WHERE account_id = $1 AND id = $2")
        .bind(account_id)
        .bind(id)
        .execute(pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(HookError::NotFound("project"));
    }
    Ok(())
}

/// Record one hook call. Returns `None` when `(project, webhook_id)` was
/// already recorded (a replay), so the caller can answer idempotently.
pub async fn record_delivery(pool: &PgPool, r: DeliveryRecord<'_>) -> Result<Option<Delivery>> {
    let sql = format!(
        "INSERT INTO hook_deliveries (id, project_id, webhook_id, action_type, recipients, email_ids, status, error)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT (project_id, webhook_id) DO NOTHING
         RETURNING {DELIVERY_COLS}"
    );
    Ok(sqlx::query_as::<_, Delivery>(&sql)
        .bind(Uuid::new_v4())
        .bind(r.project_id)
        .bind(r.webhook_id)
        .bind(r.action_type)
        .bind(r.recipients)
        .bind(r.email_ids)
        .bind(r.status)
        .bind(r.error)
        .fetch_optional(pool)
        .await?)
}

/// Has this webhook id already been handled for the project?
pub async fn delivery_exists(pool: &PgPool, project_id: Uuid, webhook_id: &str) -> Result<bool> {
    let row: Option<(i32,)> =
        sqlx::query_as("SELECT 1 FROM hook_deliveries WHERE project_id = $1 AND webhook_id = $2")
            .bind(project_id)
            .bind(webhook_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.is_some())
}

pub async fn list_deliveries(pool: &PgPool, project_id: Uuid, limit: i64) -> Result<Vec<Delivery>> {
    let sql = format!(
        "SELECT {DELIVERY_COLS} FROM hook_deliveries WHERE project_id = $1 ORDER BY created_at DESC LIMIT $2"
    );
    Ok(sqlx::query_as::<_, Delivery>(&sql)
        .bind(project_id)
        .bind(limit)
        .fetch_all(pool)
        .await?)
}
