//! Steps shared by the magic-link, OTP, verification and reset handlers.

use std::time::Duration;

use mail_types::OutgoingEmail;
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    error::AuthError,
    jwt::{self, Claims},
    projects::{self, Project},
    rate_limit, secrets,
    state::AuthState,
    templates::{self, Rendered, TemplateInput},
    token_store::Purpose,
    users,
};

/// Password-reset tokens are tighter than session tokens.
const RESET_JWT_MAX_TTL: Duration = Duration::from_secs(15 * 60);

/// What every successful login returns.
#[derive(Debug, Serialize)]
pub struct Session {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_in: u64,
    pub purpose: &'static str,
    pub user: users::User,
}

pub async fn resolve_project(state: &AuthState, slug: &str) -> Result<Project, AuthError> {
    let slug = slug.trim().to_ascii_lowercase();
    projects::find_by_slug(&state.pool, &slug)
        .await?
        .ok_or_else(|| AuthError::NotFound(format!("unknown project {slug:?}")))
}

pub fn parse_email(raw: &str) -> Result<String, AuthError> {
    secrets::normalize_email(raw)
        .ok_or_else(|| AuthError::bad_request("invalid_email", "email is not a valid address"))
}

/// IP limit first (cheap to abuse), then the per-email, per-project limit.
pub async fn enforce_rate_limits(
    state: &AuthState,
    ip: &str,
    project_id: Uuid,
    email: &str,
) -> Result<(), AuthError> {
    let cfg = &state.config;
    rate_limit::hit(
        &state.pool,
        &rate_limit::ip_bucket(ip),
        cfg.ip_rate_limit_per_hour,
    )
    .await?;
    rate_limit::hit(
        &state.pool,
        &rate_limit::email_bucket(project_id, email),
        cfg.email_rate_limit_per_hour,
    )
    .await
}

pub fn render_email(
    project: &Project,
    purpose: Purpose,
    link: Option<&str>,
    code: Option<&str>,
    ttl: Duration,
) -> Rendered {
    templates::render(&TemplateInput {
        app_name: &project.app_name,
        purpose,
        link,
        code,
        ttl_minutes: (ttl.as_secs() / 60).max(1),
        subject_override: project.subject_override(purpose),
    })
}

/// Hand the message to `mail-core`. Failures are logged, never surfaced:
/// the public endpoints answer 200 regardless, so nothing leaks.
pub async fn deliver(
    state: &AuthState,
    project: &Project,
    purpose: Purpose,
    email: &str,
    rendered: Rendered,
) {
    let message = OutgoingEmail {
        from: project.sender_header(),
        to: vec![email.to_string()],
        subject: rendered.subject,
        html: Some(rendered.html),
        text: Some(rendered.text),
        reply_to: None,
        tags: vec![
            ("category".to_string(), purpose.as_str().to_string()),
            ("project".to_string(), project.slug.clone()),
        ],
    };
    match state.sender.send(message).await {
        Ok(id) => {
            tracing::info!(project = %project.slug, purpose = purpose.as_str(), email_id = %id, "auth email queued")
        }
        Err(e) => {
            tracing::error!(project = %project.slug, purpose = purpose.as_str(), error = %e, "auth email failed")
        }
    }
}

/// Create/refresh the user row and mint the session JWT.
pub async fn issue_session(
    state: &AuthState,
    project: &Project,
    email: &str,
    purpose: Purpose,
) -> Result<Session, AuthError> {
    let user = users::upsert_login(&state.pool, project.id, email).await?;
    let ttl = match purpose {
        Purpose::PasswordReset => state.config.jwt_ttl.min(RESET_JWT_MAX_TTL),
        _ => state.config.jwt_ttl,
    };
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let claims = Claims {
        iss: state.config.issuer.clone(),
        sub: user.id.to_string(),
        aud: project.jwt_audience.clone(),
        email: user.email.clone(),
        email_verified: user.email_verified_at.is_some(),
        project: project.slug.clone(),
        purpose: purpose.as_str().to_string(),
        iat: now,
        exp: now + ttl.as_secs() as i64,
        jti: Uuid::new_v4().to_string(),
    };
    let access_token =
        jwt::sign(&state.keys, &claims).map_err(|e| AuthError::Internal(e.to_string()))?;
    Ok(Session {
        access_token,
        token_type: "Bearer",
        expires_in: ttl.as_secs(),
        purpose: purpose.as_str(),
        user,
    })
}

/// The link embedded in emails.
pub fn verify_link(state: &AuthState, token: &str) -> String {
    let base = state.config.public_base_url.trim_end_matches('/');
    format!("{base}/auth/verify?token={token}")
}
