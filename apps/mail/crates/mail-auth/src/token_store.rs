//! `auth_tokens`: one table for every single-use secret, keyed by SHA-256.

use std::time::Duration;

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::AuthError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    MagicLink,
    Otp,
    EmailVerify,
    PasswordReset,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MagicLink => "magic_link",
            Self::Otp => "otp",
            Self::EmailVerify => "email_verify",
            Self::PasswordReset => "password_reset",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "magic_link" => Some(Self::MagicLink),
            "otp" => Some(Self::Otp),
            "email_verify" => Some(Self::EmailVerify),
            "password_reset" => Some(Self::PasswordReset),
            _ => None,
        }
    }
}

#[derive(Debug, sqlx::FromRow)]
pub struct TokenRow {
    pub id: Uuid,
    pub project_id: Uuid,
    pub purpose: String,
    pub email: String,
    pub token_hash: Vec<u8>,
    pub redirect_to: Option<String>,
    pub attempts: i32,
    pub max_attempts: i32,
}

impl TokenRow {
    pub fn purpose(&self) -> Option<Purpose> {
        Purpose::parse(&self.purpose)
    }
}

pub struct NewToken<'a> {
    pub id: Uuid,
    pub project_id: Uuid,
    pub purpose: Purpose,
    pub email: &'a str,
    pub token_hash: Vec<u8>,
    pub redirect_to: Option<&'a str>,
    pub max_attempts: i32,
    pub ttl: Duration,
}

pub async fn insert(pool: &PgPool, token: NewToken<'_>) -> Result<(), AuthError> {
    let ttl = time::Duration::try_from(token.ttl)
        .map_err(|_| AuthError::Internal("token ttl out of range".into()))?;
    sqlx::query(
        "INSERT INTO auth_tokens (id, project_id, purpose, email, token_hash, redirect_to, max_attempts, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(token.id)
    .bind(token.project_id)
    .bind(token.purpose.as_str())
    .bind(token.email)
    .bind(&token.token_hash)
    .bind(token.redirect_to)
    .bind(token.max_attempts)
    .bind(OffsetDateTime::now_utc() + ttl)
    .execute(pool)
    .await?;
    Ok(())
}

/// Atomically mark a link token used and return it, only if it was unused
/// and not expired. A second call with the same hash returns `None`.
pub async fn consume_by_hash(
    pool: &PgPool,
    token_hash: &[u8],
) -> Result<Option<TokenRow>, AuthError> {
    Ok(sqlx::query_as::<_, TokenRow>(
        "UPDATE auth_tokens SET used_at = now()
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now()
         RETURNING id, project_id, purpose, email, token_hash, redirect_to, attempts, max_attempts",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?)
}

/// Where a link token wanted to send the browser, even if it is already used
/// or expired. Lets a stale link land on the app's login screen instead of a
/// JSON error. Returns `None` for a token we never issued.
pub async fn redirect_for_hash(
    pool: &PgPool,
    token_hash: &[u8],
) -> Result<Option<String>, AuthError> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT redirect_to FROM auth_tokens WHERE token_hash = $1")
            .bind(token_hash)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(r,)| r))
}

/// Retire every unused token of this purpose for the address, so only the
/// newest one is live.
pub async fn invalidate_active(
    pool: &PgPool,
    project_id: Uuid,
    email: &str,
    purpose: Purpose,
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE auth_tokens SET used_at = now()
         WHERE project_id = $1 AND email = $2 AND purpose = $3 AND used_at IS NULL",
    )
    .bind(project_id)
    .bind(email)
    .bind(purpose.as_str())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn latest_active(
    pool: &PgPool,
    project_id: Uuid,
    email: &str,
    purpose: Purpose,
) -> Result<Option<TokenRow>, AuthError> {
    Ok(sqlx::query_as::<_, TokenRow>(
        "SELECT id, project_id, purpose, email, token_hash, redirect_to, attempts, max_attempts
         FROM auth_tokens
         WHERE project_id = $1 AND email = $2 AND purpose = $3 AND used_at IS NULL AND expires_at > now()
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(project_id)
    .bind(email)
    .bind(purpose.as_str())
    .fetch_optional(pool)
    .await?)
}

/// Count one guess. When the guess budget is exhausted the row is retired in
/// the same statement. Returns `None` if the row was already retired/expired.
pub async fn record_attempt(pool: &PgPool, id: Uuid) -> Result<Option<TokenRow>, AuthError> {
    Ok(sqlx::query_as::<_, TokenRow>(
        "UPDATE auth_tokens
         SET attempts = attempts + 1,
             used_at = CASE WHEN attempts + 1 >= max_attempts THEN now() ELSE used_at END
         WHERE id = $1 AND used_at IS NULL AND expires_at > now()
         RETURNING id, project_id, purpose, email, token_hash, redirect_to, attempts, max_attempts",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn mark_used(pool: &PgPool, id: Uuid) -> Result<(), AuthError> {
    sqlx::query("UPDATE auth_tokens SET used_at = COALESCE(used_at, now()) WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}
