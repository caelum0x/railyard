//! Typed domain errors. The store folds storage failures into these so callers
//! never see raw SQL text; the HTTP layer maps them onto Resend-style errors.

use thiserror::Error;

/// The result type used across the mail domain.
pub type Result<T> = std::result::Result<T, CoreError>;

/// A mail-domain error.
#[derive(Debug, Error)]
pub enum CoreError {
    /// A request field failed validation at the boundary.
    #[error("{0}")]
    Validation(String),

    /// A required field is missing.
    #[error("The request body is missing one or more required fields: {0}")]
    MissingField(String),

    /// The requested entity does not exist.
    #[error("{kind} not found")]
    NotFound { kind: &'static str },

    /// An entity with a unique key already exists.
    #[error("{0}")]
    Conflict(String),

    /// Every recipient of the message is on the suppression list.
    #[error("Recipient `{0}` is on the suppression list.")]
    Suppressed(String),

    /// The sender's domain is not registered or not verified.
    #[error("The `{0}` domain is not verified.")]
    UnverifiedDomain(String),

    /// An API key is restricted to a domain other than the sender's.
    #[error("This API key is restricted to the `{0}` domain.")]
    DomainRestricted(String),

    /// The account is paused or suspended; sending is refused.
    #[error("This account is {0}. Sending is disabled.")]
    AccountInactive(String),

    /// The account hit one of its sending caps.
    #[error("{0}")]
    QuotaExceeded(String),

    /// The caller is authenticated but not allowed to do this.
    #[error("{0}")]
    Forbidden(String),

    /// Sandbox-tier account sending to someone outside its team.
    #[error("{0}")]
    Sandboxed(String),

    /// The content filter refused the message (phishing pattern, executable
    /// attachment, blocklisted link).
    #[error("{0}")]
    ContentBlocked(String),

    /// A signup / request throttle fired.
    #[error("{0}")]
    Throttled(String),

    /// Signups from disposable email providers are refused.
    #[error("{0}")]
    DisposableEmail(String),

    /// A DNS lookup failed (not "no records": a resolver/network failure).
    #[error("Could not check DNS for the requested host: {0}")]
    Dns(String),

    /// Key generation / signing failed.
    #[error("cryptography error: {0}")]
    Crypto(String),

    /// The underlying database failed for a reason not otherwise classified.
    #[error("database error: {0}")]
    Database(String),
}

impl CoreError {
    /// Classify a raw `sqlx::Error`, folding unique violations into
    /// [`CoreError::Conflict`] and missing rows into [`CoreError::NotFound`].
    pub fn from_sqlx(kind: &'static str, error: sqlx::Error) -> Self {
        match &error {
            sqlx::Error::RowNotFound => CoreError::NotFound { kind },
            sqlx::Error::Database(db) if db.is_unique_violation() => {
                CoreError::Conflict(format!("{kind} already exists"))
            }
            _ => CoreError::Database(error.to_string()),
        }
    }

    /// Build a validation error from any displayable message.
    pub fn validation(message: impl Into<String>) -> Self {
        CoreError::Validation(message.into())
    }
}

impl From<sqlx::Error> for CoreError {
    fn from(error: sqlx::Error) -> Self {
        CoreError::from_sqlx("row", error)
    }
}
