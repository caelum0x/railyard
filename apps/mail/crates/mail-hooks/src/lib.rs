//! # mail-hooks
//!
//! Supabase Auth "Send Email Hook" for Scribase Mail. Supabase POSTs
//! `{ user, email_data }` signed with Standard Webhooks; we verify the
//! signature, pick the template for `email_action_type`, build the verify
//! link `{site_url}/auth/v1/verify?token={token_hash}&type=...&redirect_to=...`
//! and send through mail-core on behalf of the project's account. Per-project
//! settings live in `hook_*` tables.
//!
//! Independent implementation, written without reference to useSend source.
//! Contract: supabase.com/docs/guides/auth/auth-hooks/send-email-hook and
//! standardwebhooks.com.

pub mod config;
pub mod core_adapter;
pub mod error;
pub mod payload;
pub mod projects;
pub mod render;
pub mod routes;
pub mod signature;
pub mod templates;

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::Router;
use mail_core::{CoreConfig, PgStore};
use sqlx::PgPool;

pub use config::HooksConfig;
pub use error::HookError;

/// Shared state; cheap to clone.
#[derive(Clone)]
pub struct HookState {
    pub pool: PgPool,
    pub store: PgStore,
    /// mail-core settings the per-account sends run with.
    pub core_cfg: Arc<CoreConfig>,
    pub cfg: Arc<HooksConfig>,
}

impl HookState {
    pub fn new(store: PgStore, core_cfg: Arc<CoreConfig>, cfg: HooksConfig) -> Self {
        Self {
            pool: store.pool().clone(),
            store,
            core_cfg,
            cfg: Arc::new(cfg),
        }
    }
}

/// Apply the `hook_*` schema (idempotent).
pub async fn migrate(pool: &PgPool) -> Result<(), HookError> {
    projects::migrate(pool).await
}

/// The router, ready to merge into mail-server's app or serve alone.
pub fn router(state: HookState) -> Router {
    let limit = state.cfg.max_body_bytes;
    routes::router()
        .layer(DefaultBodyLimit::max(limit))
        .with_state(state)
}
