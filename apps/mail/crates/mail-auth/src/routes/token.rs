//! `GET /.well-known/jwks.json` and `POST /auth/token/verify`.

use axum::{
    extract::State,
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::{error::AuthError, jwt, state::AuthState};

const MAX_JWT_LEN: usize = 8192;

pub async fn jwks(State(state): State<AuthState>) -> Response {
    let mut response = Json(state.keys.jwks()).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("public, max-age=300"),
    );
    response
}

#[derive(Debug, Deserialize)]
pub struct VerifyTokenRequest {
    pub token: String,
    /// Optional: also require `aud` to equal this value.
    pub audience: Option<String>,
}

/// For apps without a JWT library. 200 with claims, 401 otherwise.
pub async fn verify_token(
    State(state): State<AuthState>,
    Json(body): Json<VerifyTokenRequest>,
) -> Result<Json<Value>, AuthError> {
    let token = body.token.trim();
    if token.is_empty() || token.len() > MAX_JWT_LEN {
        return Err(AuthError::Unauthorized("malformed token".into()));
    }
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let claims =
        jwt::verify(&state.keys, token, now).map_err(|e| AuthError::Unauthorized(e.to_string()))?;
    if let Some(expected) = body.audience.as_deref() {
        if claims.aud != expected {
            return Err(AuthError::Unauthorized("audience mismatch".into()));
        }
    }
    Ok(Json(json!({
        "valid": true,
        "claims": claims,
        "expires_in": claims.exp - now,
    })))
}
