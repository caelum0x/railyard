//! `POST /auth/otp` sends a six-digit code; `POST /auth/otp/verify` redeems it.

use axum::{extract::State, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    client_ip::ClientIp,
    error::AuthError,
    flow::{self, Session},
    secrets,
    state::AuthState,
    token_store::{self, NewToken, Purpose, TokenRow},
};

#[derive(Debug, Deserialize)]
pub struct OtpRequest {
    pub email: String,
    pub project: String,
}

#[derive(Debug, Deserialize)]
pub struct OtpVerifyRequest {
    pub email: String,
    pub project: String,
    pub code: String,
}

pub async fn request_otp(
    State(state): State<AuthState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<OtpRequest>,
) -> Result<Json<Value>, AuthError> {
    let email = flow::parse_email(&body.email)?;
    let project = flow::resolve_project(&state, &body.project).await?;
    flow::enforce_rate_limits(&state, &ip, project.id, &email).await?;

    // Only the newest code is live.
    token_store::invalidate_active(&state.pool, project.id, &email, Purpose::Otp).await?;

    let ttl = state.config.otp_ttl;
    let id = Uuid::new_v4();
    let code = secrets::new_otp_code();
    token_store::insert(
        &state.pool,
        NewToken {
            id,
            project_id: project.id,
            purpose: Purpose::Otp,
            email: &email,
            token_hash: secrets::hash_otp(id, &code),
            redirect_to: None,
            max_attempts: state.config.otp_max_attempts,
            ttl,
        },
    )
    .await?;

    let rendered = flow::render_email(&project, Purpose::Otp, None, Some(&code), ttl);
    flow::deliver(&state, &project, Purpose::Otp, &email, rendered).await;

    Ok(Json(json!({
        "ok": true,
        "message": "If that address can receive mail, a code is on its way.",
        "expires_in": ttl.as_secs(),
        "max_attempts": state.config.otp_max_attempts,
    })))
}

pub async fn verify_otp(
    State(state): State<AuthState>,
    Json(body): Json<OtpVerifyRequest>,
) -> Result<Json<Session>, AuthError> {
    let email = flow::parse_email(&body.email)?;
    let project = flow::resolve_project(&state, &body.project).await?;
    let code = body.code.trim();
    if !secrets::is_otp_shape(code) {
        return Err(invalid_code(None));
    }

    let active = token_store::latest_active(&state.pool, project.id, &email, Purpose::Otp)
        .await?
        .ok_or_else(|| invalid_code(None))?;
    let counted = token_store::record_attempt(&state.pool, active.id)
        .await?
        .ok_or_else(|| invalid_code(None))?;

    if !secrets::ct_eq(&counted.token_hash, &secrets::hash_otp(counted.id, code)) {
        return Err(wrong_code(&counted));
    }

    token_store::mark_used(&state.pool, counted.id).await?;
    let session = flow::issue_session(&state, &project, &email, Purpose::Otp).await?;
    Ok(Json(session))
}

fn wrong_code(row: &TokenRow) -> AuthError {
    let remaining = (row.max_attempts - row.attempts).max(0);
    if remaining == 0 {
        AuthError::bad_request(
            "too_many_attempts",
            "Too many wrong codes. This code is no longer valid; request a new one.",
        )
    } else {
        invalid_code(Some(remaining))
    }
}

fn invalid_code(remaining: Option<i32>) -> AuthError {
    match remaining {
        Some(1) => {
            AuthError::bad_request("invalid_code", "That code is not right. 1 attempt left.")
        }
        Some(n) => AuthError::bad_request(
            "invalid_code",
            format!("That code is not right. {n} attempts left."),
        ),
        None => AuthError::bad_request(
            "invalid_code",
            "That code is invalid or expired. Request a new one.",
        ),
    }
}
