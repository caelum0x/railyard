//! `Idempotency-Key` replay store (24 h window). The scope id is the API key
//! for key callers and the account for dashboard (JWT) callers.

use serde_json::Value;
use uuid::Uuid;

use super::PgStore;
use crate::error::Result;

/// What we find for a presented idempotency key.
pub enum IdempotencyHit {
    /// Same key, same body: replay this response.
    Replay(Value),
    /// Same key, different body: the caller changed the request.
    Mismatch,
}

impl PgStore {
    pub async fn idempotency_lookup(
        &self,
        scope_id: Uuid,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<IdempotencyHit>> {
        let row: Option<(String, Value)> = sqlx::query_as(
            "SELECT request_hash, response FROM mail_idempotency_keys
             WHERE api_key_id = $1 AND key = $2 AND created_at > now() - interval '24 hours'",
        )
        .bind(scope_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(stored_hash, response)| {
            if stored_hash == request_hash {
                IdempotencyHit::Replay(response)
            } else {
                IdempotencyHit::Mismatch
            }
        }))
    }

    pub async fn idempotency_store(
        &self,
        account_id: Uuid,
        scope_id: Uuid,
        key: &str,
        request_hash: &str,
        response: &Value,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO mail_idempotency_keys (account_id, api_key_id, key, request_hash, response)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (api_key_id, key) DO UPDATE
               SET request_hash = EXCLUDED.request_hash, response = EXCLUDED.response, created_at = now()",
        )
        .bind(account_id)
        .bind(scope_id)
        .bind(key)
        .bind(request_hash)
        .bind(response)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
