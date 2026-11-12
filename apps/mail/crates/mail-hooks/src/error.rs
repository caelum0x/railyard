//! Error type and the response shape Supabase's docs show for hook errors:
//! `{ "error": { "http_code": 401, "message": "..." } }`.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HookError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Unprocessable(String),
    #[error("send failed: {0}")]
    Send(String),
    #[error("database error: {0}")]
    Database(String),
}

impl HookError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Unprocessable(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Send(_) => StatusCode::BAD_GATEWAY,
            Self::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// Message safe to return to the caller (storage details stay in logs).
    fn public_message(&self) -> String {
        match self {
            Self::Database(e) => {
                tracing::error!(error = %e, "hook database failure");
                "Internal error".to_string()
            }
            other => other.to_string(),
        }
    }
}

impl IntoResponse for HookError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = json!({
            "error": {
                "http_code": status.as_u16(),
                "message": self.public_message(),
            }
        });
        (status, Json(body)).into_response()
    }
}

impl From<sqlx::Error> for HookError {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::RowNotFound => HookError::NotFound("project"),
            sqlx::Error::Database(db) if db.is_unique_violation() => {
                HookError::Conflict("already exists".into())
            }
            _ => HookError::Database(e.to_string()),
        }
    }
}

impl From<mail_core::CoreError> for HookError {
    fn from(e: mail_core::CoreError) -> Self {
        HookError::Database(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, HookError>;
