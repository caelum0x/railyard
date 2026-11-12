//! API key queries. Keys are only ever stored as SHA-256 hashes and belong
//! to exactly one account.

use uuid::Uuid;

use super::PgStore;
use crate::error::{CoreError, Result};
use crate::model::ApiKey;

const COLS: &str = "id, account_id, name, key_hash, key_prefix, permission, domain_id, is_test, \
    created_at, last_used_at, revoked_at";

/// Everything needed to insert a key row.
pub struct NewApiKeyRow<'a> {
    pub account_id: Uuid,
    pub name: &'a str,
    pub hash: &'a str,
    pub prefix: &'a str,
    pub permission: &'a str,
    pub domain_id: Option<Uuid>,
    pub is_test: bool,
}

impl PgStore {
    pub async fn insert_api_key(&self, row: NewApiKeyRow<'_>) -> Result<ApiKey> {
        let sql = format!(
            "INSERT INTO mail_api_keys (id, account_id, name, key_hash, key_prefix, permission, domain_id, is_test)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {COLS}"
        );
        sqlx::query_as::<_, ApiKey>(&sql)
            .bind(Uuid::new_v4())
            .bind(row.account_id)
            .bind(row.name)
            .bind(row.hash)
            .bind(row.prefix)
            .bind(row.permission)
            .bind(row.domain_id)
            .bind(row.is_test)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("api_key", e))
    }

    /// Look up an active key by the hash of the presented token. This is the
    /// authentication step, so it is deliberately unscoped: the key tells us
    /// the account.
    pub async fn api_key_by_hash(&self, hash: &str) -> Result<Option<ApiKey>> {
        let sql =
            format!("SELECT {COLS} FROM mail_api_keys WHERE key_hash = $1 AND revoked_at IS NULL");
        Ok(sqlx::query_as::<_, ApiKey>(&sql)
            .bind(hash)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn list_api_keys(&self, account_id: Uuid) -> Result<Vec<ApiKey>> {
        let sql = format!(
            "SELECT {COLS} FROM mail_api_keys WHERE account_id = $1 AND revoked_at IS NULL
             ORDER BY created_at DESC"
        );
        Ok(sqlx::query_as::<_, ApiKey>(&sql)
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Soft-delete: the row stays for audit, the key stops authenticating.
    pub async fn revoke_api_key(&self, account_id: Uuid, id: Uuid) -> Result<ApiKey> {
        let sql = format!(
            "UPDATE mail_api_keys SET revoked_at = now()
             WHERE id = $1 AND account_id = $2 AND revoked_at IS NULL RETURNING {COLS}"
        );
        sqlx::query_as::<_, ApiKey>(&sql)
            .bind(id)
            .bind(account_id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(CoreError::NotFound { kind: "api_key" })
    }

    pub async fn touch_api_key(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE mail_api_keys SET last_used_at = now() WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
