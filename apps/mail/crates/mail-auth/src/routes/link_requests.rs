//! `POST /auth/magic-link`, `/auth/email-verification`, `/auth/password-reset`.
//! Same body, same token machinery, different `purpose`.

use axum::{extract::State, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    client_ip::ClientIp,
    error::AuthError,
    flow,
    redirect::validate_redirect,
    secrets,
    state::AuthState,
    token_store::{self, NewToken, Purpose},
};

#[derive(Debug, Deserialize)]
pub struct LinkRequest {
    pub email: String,
    pub redirect_to: String,
    pub project: String,
}

pub async fn magic_link(
    state: State<AuthState>,
    ip: ClientIp,
    body: Json<LinkRequest>,
) -> Result<Json<Value>, AuthError> {
    request_link(state, ip, body, Purpose::MagicLink).await
}

pub async fn email_verification(
    state: State<AuthState>,
    ip: ClientIp,
    body: Json<LinkRequest>,
) -> Result<Json<Value>, AuthError> {
    request_link(state, ip, body, Purpose::EmailVerify).await
}

pub async fn password_reset(
    state: State<AuthState>,
    ip: ClientIp,
    body: Json<LinkRequest>,
) -> Result<Json<Value>, AuthError> {
    request_link(state, ip, body, Purpose::PasswordReset).await
}

/// Validation errors (bad email, unknown project, disallowed redirect) are
/// real client mistakes and return 4xx. Once the request is well-formed the
/// answer is always 200, whether or not the address is known.
async fn request_link(
    State(state): State<AuthState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<LinkRequest>,
    purpose: Purpose,
) -> Result<Json<Value>, AuthError> {
    let email = flow::parse_email(&body.email)?;
    let project = flow::resolve_project(&state, &body.project).await?;
    let redirect = validate_redirect(&body.redirect_to, &project.allowed_redirect_origins)?;
    flow::enforce_rate_limits(&state, &ip, project.id, &email).await?;

    let ttl = state.config.magic_link_ttl;
    let token = secrets::new_link_token();
    token_store::insert(
        &state.pool,
        NewToken {
            id: Uuid::new_v4(),
            project_id: project.id,
            purpose,
            email: &email,
            token_hash: secrets::hash_link_token(&token),
            redirect_to: Some(redirect.as_str()),
            max_attempts: 1,
            ttl,
        },
    )
    .await?;

    let link = flow::verify_link(&state, &token);
    let rendered = flow::render_email(&project, purpose, Some(&link), None, ttl);
    flow::deliver(&state, &project, purpose, &email, rendered).await;

    Ok(Json(json!({
        "ok": true,
        "message": "If that address can receive mail, a link is on its way.",
        "expires_in": ttl.as_secs(),
    })))
}
