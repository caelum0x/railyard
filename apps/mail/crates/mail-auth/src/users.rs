//! `auth_users`: a stable id per (project, email), created on first login.

use serde::Serialize;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::AuthError;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    #[serde(with = "time::serde::rfc3339::option")]
    pub email_verified_at: Option<OffsetDateTime>,
}

/// Create the user on first sight, bump `last_login_at`, and record the
/// address as verified (every flow here proves inbox ownership).
pub async fn upsert_login(pool: &PgPool, project_id: Uuid, email: &str) -> Result<User, AuthError> {
    Ok(sqlx::query_as::<_, User>(
        "INSERT INTO auth_users (id, project_id, email, email_verified_at, last_login_at)
         VALUES ($1, $2, $3, now(), now())
         ON CONFLICT (project_id, email) DO UPDATE
            SET last_login_at = now(),
                email_verified_at = COALESCE(auth_users.email_verified_at, now())
         RETURNING id, email, email_verified_at",
    )
    .bind(Uuid::new_v4())
    .bind(project_id)
    .bind(email)
    .fetch_one(pool)
    .await?)
}
