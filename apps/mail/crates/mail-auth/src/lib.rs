//! Passwordless auth for Scribase Mail: magic links, email OTP, email
//! verification and password-reset links, ending in EdDSA session JWTs.
//!
//! Independent implementation, written without reference to useSend source.
//!
//! Public surface: [`router`], [`migrate`], [`AuthState`], [`AuthConfig`],
//! [`SigningKeys`].

mod admin_auth;
mod client_ip;
mod config;
mod error;
mod flow;
mod jwt;
mod keys;
mod projects;
mod rate_limit;
mod redirect;
mod routes;
mod secrets;
mod state;
mod templates;
mod token_store;
mod users;

pub use config::{AuthConfig, ConfigError};
pub use error::AuthError;
pub use jwt::Claims;
pub use keys::{KeyError, SigningKeys};
pub use state::AuthState;

use sqlx::PgPool;

/// Run the `auth_*` migrations. Safe to call on every start.
///
/// Uses a timestamp version namespace and ignores migrations from other
/// crates that share the same `_sqlx_migrations` table.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    migrator.run(pool).await
}

/// Build the auth router. Merge it into the main server router.
pub fn router(state: AuthState) -> axum::Router {
    routes::router(state)
}
