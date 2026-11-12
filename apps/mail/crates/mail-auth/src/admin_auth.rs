//! `Authorization: Bearer <AUTH_ADMIN_TOKEN>` guard for the admin routes.

use axum::{extract::FromRequestParts, http::request::Parts};

use crate::{error::AuthError, secrets::ct_eq_hashed, state::AuthState};

/// Present only when the request carried the correct admin token.
pub struct AdminAuth;

impl FromRequestParts<AuthState> for AdminAuth {
    type Rejection = AuthError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AuthState,
    ) -> Result<Self, Self::Rejection> {
        let Some(expected) = state.config.admin_token.as_deref() else {
            return Err(AuthError::AdminDisabled);
        };
        let presented = bearer_token(parts)
            .ok_or_else(|| AuthError::Unauthorized("missing bearer token".into()))?;
        if ct_eq_hashed(presented.as_bytes(), expected.as_bytes()) {
            Ok(AdminAuth)
        } else {
            Err(AuthError::Unauthorized("invalid admin token".into()))
        }
    }
}

pub fn bearer_token(parts: &Parts) -> Option<&str> {
    let header = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let (scheme, token) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    (!token.is_empty()).then_some(token)
}
