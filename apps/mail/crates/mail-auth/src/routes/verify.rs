//! `GET /auth/verify?token=` consumes a link token and hands back a session.
//!
//! A bad, expired or already-used link answers JSON 400 to API clients. A
//! browser (`Accept: text/html`) is sent back to the app the link was issued
//! for with `#error=invalid_token` (so it can show "link expired, request a
//! new one"), or, when the token was never ours, a plain HTML page.

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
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
/// Error code carried in the fragment back to the app.
const INVALID_TOKEN_CODE: &str = "invalid_token";
const INVALID_TOKEN_MESSAGE: &str = "This link is invalid, expired, or was already used.";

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
        return invalid_for(&state, &headers, None).await;
    }

    let hash = secrets::hash_link_token(token);
    let Some(row) = token_store::consume_by_hash(&state.pool, &hash).await? else {
        return invalid_for(&state, &headers, Some(&hash)).await;
    };
    let Some(purpose) = row.purpose().filter(|p| *p != Purpose::Otp) else {
        return invalid_for(&state, &headers, Some(&hash)).await;
    };
    let project = projects::get(&state.pool, row.project_id).await?;
    let session = flow::issue_session(&state, &project, &row.email, purpose).await?;

    let redirect_to = row.redirect_to.as_deref().and_then(|r| Url::parse(r).ok());
    match redirect_to {
        Some(url) if !wants_json(&headers) => Ok(redirect_with_session(url, &session)),
        _ => Ok(json_response(&session, row.redirect_to.as_deref())),
    }
}

fn invalid_token() -> AuthError {
    AuthError::bad_request(INVALID_TOKEN_CODE, INVALID_TOKEN_MESSAGE)
}

/// The failure response for a bad/used/expired link. API clients get the
/// JSON error. Browsers are redirected to the app the link was issued for
/// (`<redirect_to>#error=invalid_token`, the same allow-listed URL the link
/// would have landed on) or, when there is no such app, shown an HTML page.
async fn invalid_for(
    state: &AuthState,
    headers: &HeaderMap,
    hash: Option<&[u8]>,
) -> Result<Response, AuthError> {
    if !wants_html(headers) {
        return Err(invalid_token());
    }
    let app = match hash {
        Some(h) => token_store::redirect_for_hash(&state.pool, h).await?,
        None => None,
    };
    match app.as_deref().and_then(|r| Url::parse(r).ok()) {
        Some(url) => {
            let target = with_fragment(url, &[("error", INVALID_TOKEN_CODE)]);
            let mut response = Redirect::to(target.as_str()).into_response();
            *response.status_mut() = StatusCode::SEE_OTHER;
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            Ok(response)
        }
        None => Ok(invalid_link_page()),
    }
}

fn invalid_link_page() -> Response {
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Sign-in link expired</title>\
         <style>body{{font:16px system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1rem;color:#111}}\
         p{{color:#444;line-height:1.5}}</style></head>\
         <body><h1>This sign-in link no longer works</h1>\
         <p>{INVALID_TOKEN_MESSAGE} Go back to the app and request a new link; each link works once and expires after a few minutes.</p>\
         </body></html>"
    );
    let mut response = (StatusCode::BAD_REQUEST, Html(body)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn accept(headers: &HeaderMap) -> &str {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

fn wants_json(headers: &HeaderMap) -> bool {
    accept(headers).contains("application/json")
}

/// A browser tab: `text/html` listed and JSON not explicitly asked for.
fn wants_html(headers: &HeaderMap) -> bool {
    let a = accept(headers);
    a.contains("text/html") && !a.contains("application/json")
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
