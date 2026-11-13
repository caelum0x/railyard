//! Resend-shaped errors: `{ "statusCode": 422, "name": "validation_error", "message": "..." }`.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use mail_core::CoreError;
use serde_json::json;

/// An HTTP error with Resend's wire shape.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub name: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, name: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            name,
            message: message.into(),
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            message,
        )
    }

    pub fn missing_field(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "missing_required_field",
            message,
        )
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "validation_error", message)
    }

    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "The requested endpoint does not exist.",
        )
    }

    pub fn missing_api_key() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "missing_api_key",
            "Missing API Key",
        )
    }

    pub fn invalid_api_key() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "validation_error",
            "API key is invalid",
        )
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }

    pub fn missing_account_id() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "missing_account_id",
            "Session callers must send the `X-Account-Id` header.",
        )
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", message)
    }

    pub fn restricted_api_key() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "restricted_api_key",
            "This API key is restricted to only send emails.",
        )
    }

    pub fn rate_limited() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_exceeded",
            "Too many requests. Please limit the number of requests per second.",
        )
    }

    pub fn internal(detail: impl Into<String>) -> Self {
        tracing::error!(detail = %detail.into(), "request failed");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "application_error",
            "An unexpected error occurred.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.status.is_client_error() {
            tracing::debug!(status = %self.status, name = self.name, message = %self.message, "request rejected");
        }
        let body = json!({
            "statusCode": self.status.as_u16(),
            "name": self.name,
            "message": self.message,
        });
        (self.status, Json(body)).into_response()
    }
}

impl From<CoreError> for ApiError {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::Validation(m) => ApiError::validation(m),
            CoreError::MissingField(_) => ApiError::missing_field(error.to_string()),
            CoreError::NotFound { .. } => ApiError::not_found(),
            CoreError::Conflict(m) => ApiError::new(StatusCode::CONFLICT, "validation_error", m),
            CoreError::Suppressed(_)
            | CoreError::UnverifiedDomain(_)
            | CoreError::DomainRestricted(_) => {
                ApiError::new(StatusCode::FORBIDDEN, "validation_error", error.to_string())
            }
            CoreError::AccountInactive(ref status) => ApiError::new(
                StatusCode::FORBIDDEN,
                if status == "paused" {
                    "account_paused"
                } else {
                    "account_suspended"
                },
                error.to_string(),
            ),
            CoreError::QuotaExceeded(m) => {
                ApiError::new(StatusCode::TOO_MANY_REQUESTS, "quota_exceeded", m)
            }
            CoreError::Forbidden(m) => ApiError::forbidden(m),
            CoreError::Sandboxed(m) => {
                ApiError::new(StatusCode::FORBIDDEN, "sandbox_restricted", m)
            }
            CoreError::ContentBlocked(m) => {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "content_blocked", m)
            }
            CoreError::Throttled(m) => {
                ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limit_exceeded", m)
            }
            CoreError::DisposableEmail(m) => {
                ApiError::new(StatusCode::FORBIDDEN, "disposable_email", m)
            }
            CoreError::Dns(m) => {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "dns_lookup_failed", m)
            }
            CoreError::Crypto(m) | CoreError::Database(m) => ApiError::internal(m),
        }
    }
}

/// Axum JSON rejection → Resend-style 400.
impl From<axum::extract::rejection::JsonRejection> for ApiError {
    fn from(rejection: axum::extract::rejection::JsonRejection) -> Self {
        ApiError::bad_request(format!("Invalid JSON body: {}", rejection.body_text()))
    }
}
