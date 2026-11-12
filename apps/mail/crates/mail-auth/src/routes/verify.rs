//! `GET /auth/verify?token=` consumes a link token and hands back a session.

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Json,
};
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::{
    error::AuthError,
    flow::{self, Session},
    projects,
    redirect::with_fragment,
    secrets,
    state::AuthState,
    token_store::{self, Purpose},
};

const MAX_TOKEN_LEN: usize = 256;

#[derive(Debug, Deserialize)]
pub struct VerifyQuery {
    pub token: String,
}

pub async fn verify_link(
    State(state): State<AuthState>,
    headers: HeaderMap,
    Query(query): Query<VerifyQuery>,
) -> Result<Response, AuthError> {
    let token = query.token.trim();
    if token.is_empty() || token.len() > MAX_TOKEN_LEN {
        return Err(invalid_token());
    }

    let row = token_store::consume_by_hash(&state.pool, &secrets::hash_link_token(token))
        .await?
        .ok_or_else(invalid_token)?;
    let purpose = row
        .purpose()
        .filter(|p| *p != Purpose::Otp)
        .ok_or_else(invalid_token)?;
    let project = projects::get(&state.pool, row.project_id).await?;
    let session = flow::issue_session(&state, &project, &row.email, purpose).await?;

    let redirect_to = row.redirect_to.as_deref().and_then(|r| Url::parse(r).ok());
    match redirect_to {
        Some(url) if !wants_json(&headers) => Ok(redirect_with_session(url, &session)),
        _ => Ok(json_response(&session, row.redirect_to.as_deref())),
    }
}

fn invalid_token() -> AuthError {
    AuthError::bad_request(
        "invalid_token",
        "This link is invalid, expired, or was already used.",
    )
}

fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|accept| accept.contains("application/json"))
        .unwrap_or(false)
}

/// The token travels in the fragment so it never appears in the receiving
/// server's request logs.
fn redirect_with_session(url: Url, session: &Session) -> Response {
    let expires_in = session.expires_in.to_string();
    let target = with_fragment(
        url,
        &[
            ("access_token", &session.access_token),
            ("token_type", session.token_type),
            ("expires_in", &expires_in),
            ("purpose", session.purpose),
        ],
    );
    let mut response = Redirect::to(target.as_str()).into_response();
    *response.status_mut() = StatusCode::SEE_OTHER;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn json_response(session: &Session, redirect_to: Option<&str>) -> Response {
    let body = json!({
        "access_token": session.access_token,
        "token_type": session.token_type,
        "expires_in": session.expires_in,
        "purpose": session.purpose,
        "user": session.user,
        "redirect_to": redirect_to,
    });
    let mut response = Json(body).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}
