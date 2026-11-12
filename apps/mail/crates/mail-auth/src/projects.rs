//! `auth_projects`: one row per app that uses this auth service.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{error::AuthError, redirect::normalize_origin, token_store::Purpose};

const MAX_ORIGINS: usize = 50;
const MAX_NAME_LEN: usize = 100;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Project {
    pub id: Uuid,
    pub slug: String,
    pub app_name: String,
    pub from_address: String,
    pub jwt_audience: String,
    pub allowed_redirect_origins: Vec<String>,
    pub subject_overrides: Value,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl Project {
    pub fn subject_override(&self, purpose: Purpose) -> Option<&str> {
        self.subject_overrides
            .get(purpose.as_str())
            .and_then(Value::as_str)
    }

    /// `"App Name <from@domain>"` with header-unsafe characters removed.
    pub fn sender_header(&self) -> String {
        let name: String = self
            .app_name
            .chars()
            .filter(|c| !matches!(c, '"' | '<' | '>' | '\r' | '\n' | '\\'))
            .collect();
        let name = name.trim();
        if name.is_empty() {
            self.from_address.clone()
        } else {
            format!("\"{name}\" <{}>", self.from_address)
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct NewProject {
    pub slug: String,
    pub app_name: String,
    pub from_address: String,
    /// Defaults to the slug.
    pub jwt_audience: Option<String>,
    #[serde(default)]
    pub allowed_redirect_origins: Vec<String>,
    pub subject_overrides: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ProjectPatch {
    pub app_name: Option<String>,
    pub from_address: Option<String>,
    pub jwt_audience: Option<String>,
    pub allowed_redirect_origins: Option<Vec<String>>,
    pub subject_overrides: Option<Value>,
}

pub async fn create(pool: &PgPool, input: NewProject) -> Result<Project, AuthError> {
    let slug = validate_slug(&input.slug)?;
    let app_name = validate_name("app_name", &input.app_name)?;
    let from_address = validate_from(&input.from_address)?;
    let audience = match input.jwt_audience {
        Some(aud) => validate_name("jwt_audience", &aud)?,
        None => slug.clone(),
    };
    let origins = validate_origins(&input.allowed_redirect_origins)?;
    let overrides = validate_overrides(
        input
            .subject_overrides
            .unwrap_or_else(|| Value::Object(Default::default())),
    )?;

    let row = sqlx::query_as::<_, Project>(
        "INSERT INTO auth_projects (id, slug, app_name, from_address, jwt_audience, allowed_redirect_origins, subject_overrides)
         VALUES ($1, $2, $3, $4, $5, $6::text[], $7::jsonb)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(&slug)
    .bind(&app_name)
    .bind(&from_address)
    .bind(&audience)
    .bind(&origins)
    .bind(&overrides)
    .fetch_one(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            AuthError::bad_request("slug_taken", format!("project slug {slug:?} already exists"))
        }
        _ => AuthError::Db(e),
    })?;
    Ok(row)
}

pub async fn list(pool: &PgPool) -> Result<Vec<Project>, AuthError> {
    Ok(
        sqlx::query_as::<_, Project>("SELECT * FROM auth_projects ORDER BY created_at")
            .fetch_all(pool)
            .await?,
    )
}

pub async fn get(pool: &PgPool, id: Uuid) -> Result<Project, AuthError> {
    sqlx::query_as::<_, Project>("SELECT * FROM auth_projects WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AuthError::NotFound("project not found".into()))
}

pub async fn find_by_slug(pool: &PgPool, slug: &str) -> Result<Option<Project>, AuthError> {
    Ok(
        sqlx::query_as::<_, Project>("SELECT * FROM auth_projects WHERE slug = $1")
            .bind(slug)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn update(pool: &PgPool, id: Uuid, patch: ProjectPatch) -> Result<Project, AuthError> {
    let app_name = patch
        .app_name
        .as_deref()
        .map(|v| validate_name("app_name", v))
        .transpose()?;
    let from_address = patch
        .from_address
        .as_deref()
        .map(validate_from)
        .transpose()?;
    let audience = patch
        .jwt_audience
        .as_deref()
        .map(|v| validate_name("jwt_audience", v))
        .transpose()?;
    let origins = patch
        .allowed_redirect_origins
        .as_deref()
        .map(validate_origins)
        .transpose()?;
    let overrides = patch
        .subject_overrides
        .map(validate_overrides)
        .transpose()?;

    sqlx::query_as::<_, Project>(
        "UPDATE auth_projects SET
            app_name = COALESCE($2, app_name),
            from_address = COALESCE($3, from_address),
            jwt_audience = COALESCE($4, jwt_audience),
            allowed_redirect_origins = COALESCE($5::text[], allowed_redirect_origins),
            subject_overrides = COALESCE($6::jsonb, subject_overrides),
            updated_at = now()
         WHERE id = $1
         RETURNING *",
    )
    .bind(id)
    .bind(app_name)
    .bind(from_address)
    .bind(audience)
    .bind(origins)
    .bind(overrides)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AuthError::NotFound("project not found".into()))
}

fn validate_slug(raw: &str) -> Result<String, AuthError> {
    let slug = raw.trim().to_ascii_lowercase();
    let shape_ok = (2..=64).contains(&slug.len())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !slug.starts_with('-')
        && !slug.ends_with('-');
    if shape_ok {
        Ok(slug)
    } else {
        Err(AuthError::bad_request(
            "invalid_slug",
            "slug must be 2-64 chars of a-z, 0-9 and '-', not starting or ending with '-'",
        ))
    }
}

fn validate_name(field: &'static str, raw: &str) -> Result<String, AuthError> {
    let value = raw.trim();
    if value.is_empty() || value.len() > MAX_NAME_LEN || value.chars().any(char::is_control) {
        return Err(AuthError::bad_request(
            "invalid_field",
            format!("{field} must be 1-{MAX_NAME_LEN} printable characters"),
        ));
    }
    Ok(value.to_string())
}

fn validate_from(raw: &str) -> Result<String, AuthError> {
    crate::secrets::normalize_email(raw).ok_or_else(|| {
        AuthError::bad_request(
            "invalid_from_address",
            "from_address must be a bare email address",
        )
    })
}

fn validate_origins(raw: &[String]) -> Result<Vec<String>, AuthError> {
    if raw.len() > MAX_ORIGINS {
        return Err(AuthError::bad_request(
            "too_many_origins",
            format!("at most {MAX_ORIGINS} origins"),
        ));
    }
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    for entry in raw {
        let origin =
            normalize_origin(entry).map_err(|why| AuthError::bad_request("invalid_origin", why))?;
        if !out.contains(&origin) {
            out.push(origin);
        }
    }
    Ok(out)
}

fn validate_overrides(value: Value) -> Result<Value, AuthError> {
    let Some(map) = value.as_object() else {
        return Err(AuthError::bad_request(
            "invalid_subject_overrides",
            "subject_overrides must be an object",
        ));
    };
    for (key, subject) in map {
        if Purpose::parse(key).is_none() {
            return Err(AuthError::bad_request(
                "invalid_subject_overrides",
                format!(
                    "unknown purpose {key:?}; use magic_link, otp, email_verify or password_reset"
                ),
            ));
        }
        match subject.as_str() {
            Some(s)
                if !s.trim().is_empty() && s.len() <= 200 && !s.chars().any(char::is_control) => {}
            _ => {
                return Err(AuthError::bad_request(
                    "invalid_subject_overrides",
                    format!("subject for {key:?} must be a 1-200 character string"),
                ))
            }
        }
    }
    Ok(value)
}
