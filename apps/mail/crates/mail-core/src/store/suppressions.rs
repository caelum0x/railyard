//! Suppression lists. Each account has its own list (bounces, complaints,
//! unsubscribes, manual entries); hard bounces and complaints are also written
//! to the global list, which applies to every account.

use uuid::Uuid;

use super::PgStore;
use crate::address::normalize;
use crate::error::Result;
use crate::model::Suppression;

/// Reasons that also go on the global list.
fn is_global_reason(reason: &str) -> bool {
    matches!(reason, "hard_bounce" | "complaint")
}

/// Escape `LIKE` metacharacters so a search for `100%` or `a_b` is literal.
fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl PgStore {
    /// Add (or keep the earliest) suppression for an address in an account,
    /// mirroring hard bounces and complaints onto the global list.
    pub async fn suppress(
        &self,
        account_id: Uuid,
        address: &str,
        reason: &str,
        source_email_id: Option<Uuid>,
        detail: Option<&str>,
    ) -> Result<()> {
        let address = normalize(address);
        sqlx::query(
            "INSERT INTO mail_suppressions (account_id, address, reason, source_email_id, detail)
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (account_id, address) DO NOTHING",
        )
        .bind(account_id)
        .bind(&address)
        .bind(reason)
        .bind(source_email_id)
        .bind(detail)
        .execute(&self.pool)
        .await?;
        if is_global_reason(reason) {
            sqlx::query(
                "INSERT INTO mail_global_suppressions (address, reason, source_email_id, detail)
                 VALUES ($1, $2, $3, $4) ON CONFLICT (address) DO NOTHING",
            )
            .bind(&address)
            .bind(reason)
            .bind(source_email_id)
            .bind(detail)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// Add an address straight to the global list (every account). Used by
    /// the OCI suppression mirror: the relay sees bounces and complaints for
    /// all tenants, so its entries protect everyone. Returns `true` when the
    /// address was new.
    pub async fn upsert_global_suppression(
        &self,
        address: &str,
        reason: &str,
        detail: Option<&str>,
    ) -> Result<bool> {
        let done = sqlx::query(
            "INSERT INTO mail_global_suppressions (address, reason, detail)
             VALUES ($1, $2, $3) ON CONFLICT (address) DO NOTHING",
        )
        .bind(normalize(address))
        .bind(reason)
        .bind(detail)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Which of `addresses` are suppressed for this account (its own list or
    /// the global one), lowercased.
    pub async fn suppressed_among(
        &self,
        account_id: Uuid,
        addresses: &[String],
    ) -> Result<Vec<String>> {
        let lowered: Vec<String> = addresses.iter().map(|a| normalize(a)).collect();
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT address FROM mail_suppressions WHERE account_id = $1 AND address = ANY($2)
             UNION
             SELECT address FROM mail_global_suppressions WHERE address = ANY($2)",
        )
        .bind(account_id)
        .bind(&lowered)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(a,)| a).collect())
    }

    /// Newest first. `query` matches a substring of the address or the reason
    /// (case-insensitive); `None` lists everything.
    pub async fn list_suppressions(
        &self,
        account_id: Uuid,
        limit: i64,
        query: Option<&str>,
    ) -> Result<Vec<Suppression>> {
        let pattern = query
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| format!("%{}%", like_escape(q)));
        Ok(sqlx::query_as::<_, Suppression>(
            "SELECT account_id, address, reason, source_email_id, detail, created_at
             FROM mail_suppressions
             WHERE account_id = $1
               AND ($3::text IS NULL OR address ILIKE $3 ESCAPE '\\' OR reason ILIKE $3 ESCAPE '\\')
             ORDER BY created_at DESC LIMIT $2",
        )
        .bind(account_id)
        .bind(limit)
        .bind(pattern)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Remove an address from the account's list. The global list is not
    /// touched: a hard bounce elsewhere still protects everyone.
    pub async fn unsuppress(&self, account_id: Uuid, address: &str) -> Result<bool> {
        let done =
            sqlx::query("DELETE FROM mail_suppressions WHERE account_id = $1 AND address = $2")
                .bind(account_id)
                .bind(normalize(address))
                .execute(&self.pool)
                .await?;
        Ok(done.rows_affected() > 0)
    }
}
