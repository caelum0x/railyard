//! Postgres store. One `PgStore` wraps the pool; each sub-module adds the
//! queries for one aggregate. Every tenant-visible query takes an
//! `account_id`; the few unscoped lookups are for the workers.

mod abuse;
mod accounts;
mod api_keys;
mod audit;
mod billing;
mod credits;
mod domains;
mod emails;
mod idempotency;
mod plans;
mod suppressions;
mod usage;
mod webhooks;

pub use abuse::{AbuseAlert, ReputationStats};
pub use accounts::NewInvite;
pub use api_keys::NewApiKeyRow;
pub use audit::{AuditPage, AuditRecord};
pub use billing::{BillingCustomer, BillingUpdate, UsageReport};
pub use credits::CreditTopup;
pub use domains::NewDomainRow;
pub use emails::{EmailPage, NewEmailRow};
pub use idempotency::IdempotencyHit;
pub use usage::UsageTotals;
pub use webhooks::WebhookPatch;

use sqlx::PgPool;

use crate::error::Result;

/// Postgres-backed store. Cheap to clone (pool handle).
#[derive(Clone, Debug)]
pub struct PgStore {
    pool: PgPool,
}

impl PgStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The underlying pool, for callers that run their own queries.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Run the embedded migrations. Other crates (mail-auth) share the
    /// `_sqlx_migrations` table, so their versions are ignored here.
    pub async fn migrate(&self) -> Result<()> {
        let mut migrator = sqlx::migrate!("./migrations");
        migrator.set_ignore_missing(true);
        migrator
            .run(&self.pool)
            .await
            .map_err(|e| crate::error::CoreError::Database(e.to_string()))
    }

    /// Cheap liveness probe for `/healthz`.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Read a setting if present.
    pub async fn setting(&self, key: &str) -> Result<Option<String>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM mail_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(v,)| v))
    }

    /// Write (insert or replace) a setting.
    pub async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO mail_settings (key, value) VALUES ($1, $2)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Read a setting, inserting `default_value()` when absent (atomic).
    pub async fn setting_or_init(
        &self,
        key: &str,
        default_value: impl FnOnce() -> String,
    ) -> Result<String> {
        let existing: Option<(String,)> =
            sqlx::query_as("SELECT value FROM mail_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        if let Some((value,)) = existing {
            return Ok(value);
        }
        let (value,): (String,) = sqlx::query_as(
            "INSERT INTO mail_settings (key, value) VALUES ($1, $2)
             ON CONFLICT (key) DO UPDATE SET value = mail_settings.value
             RETURNING value",
        )
        .bind(key)
        .bind(default_value())
        .fetch_one(&self.pool)
        .await?;
        Ok(value)
    }
}
