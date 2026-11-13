//! Billing state: the Dodo customer/subscription behind an account, processed
//! webhook ids (idempotency) and the overage usage-report outbox.

use time::OffsetDateTime;
use uuid::Uuid;

use super::PgStore;
use crate::error::Result;

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct BillingCustomer {
    pub account_id: Uuid,
    pub dodo_customer_id: Option<String>,
    pub dodo_subscription_id: Option<String>,
    pub status: String,
    pub plan: Option<String>,
    pub current_period_end: Option<OffsetDateTime>,
    pub downgrade_at: Option<OffsetDateTime>,
    pub last_event_type: Option<String>,
    pub last_event_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Fields a webhook may set; `None` keeps the stored value, except
/// `clear_downgrade` which resets `downgrade_at`.
#[derive(Debug, Clone, Default)]
pub struct BillingUpdate<'a> {
    pub dodo_customer_id: Option<&'a str>,
    pub dodo_subscription_id: Option<&'a str>,
    pub status: Option<&'a str>,
    pub plan: Option<&'a str>,
    pub current_period_end: Option<OffsetDateTime>,
    pub downgrade_at: Option<OffsetDateTime>,
    pub clear_downgrade: bool,
    pub event_type: Option<&'a str>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UsageReport {
    pub event_id: String,
    pub account_id: Uuid,
    pub period: String,
    pub seq: i32,
    pub quantity: i64,
}

const CUST_COLS: &str =
    "account_id, dodo_customer_id, dodo_subscription_id, status, plan, current_period_end, \
    downgrade_at, last_event_type, last_event_at, created_at, updated_at";

impl PgStore {
    pub async fn billing_customer(&self, account_id: Uuid) -> Result<Option<BillingCustomer>> {
        let sql = format!("SELECT {CUST_COLS} FROM mail_billing_customers WHERE account_id = $1");
        Ok(sqlx::query_as::<_, BillingCustomer>(&sql)
            .bind(account_id)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Find the account behind a Dodo subscription or customer id.
    pub async fn account_for_dodo_ids(
        &self,
        subscription_id: Option<&str>,
        customer_id: Option<&str>,
    ) -> Result<Option<Uuid>> {
        let row: Option<(Uuid,)> = sqlx::query_as(
            "SELECT account_id FROM mail_billing_customers
             WHERE ($1::text IS NOT NULL AND dodo_subscription_id = $1)
                OR ($2::text IS NOT NULL AND dodo_customer_id = $2)
             ORDER BY (dodo_subscription_id = $1) DESC NULLS LAST LIMIT 1",
        )
        .bind(subscription_id)
        .bind(customer_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(id,)| id))
    }

    pub async fn upsert_billing_customer(
        &self,
        account_id: Uuid,
        u: BillingUpdate<'_>,
    ) -> Result<BillingCustomer> {
        let sql = format!(
            "INSERT INTO mail_billing_customers
                (account_id, dodo_customer_id, dodo_subscription_id, status, plan, current_period_end,
                 downgrade_at, last_event_type, last_event_at)
             VALUES ($1, $2, $3, COALESCE($4, 'none'), $5, $6, $7, $8, CASE WHEN $8 IS NULL THEN NULL ELSE now() END)
             ON CONFLICT (account_id) DO UPDATE SET
                dodo_customer_id     = COALESCE(EXCLUDED.dodo_customer_id, mail_billing_customers.dodo_customer_id),
                dodo_subscription_id = COALESCE(EXCLUDED.dodo_subscription_id, mail_billing_customers.dodo_subscription_id),
                status               = COALESCE($4, mail_billing_customers.status),
                plan                 = COALESCE(EXCLUDED.plan, mail_billing_customers.plan),
                current_period_end   = COALESCE(EXCLUDED.current_period_end, mail_billing_customers.current_period_end),
                downgrade_at         = CASE WHEN $9 THEN NULL ELSE COALESCE(EXCLUDED.downgrade_at, mail_billing_customers.downgrade_at) END,
                last_event_type      = COALESCE(EXCLUDED.last_event_type, mail_billing_customers.last_event_type),
                last_event_at        = CASE WHEN $8 IS NULL THEN mail_billing_customers.last_event_at ELSE now() END,
                updated_at           = now()
             RETURNING {CUST_COLS}"
        );
        Ok(sqlx::query_as::<_, BillingCustomer>(&sql)
            .bind(account_id)
            .bind(u.dodo_customer_id)
            .bind(u.dodo_subscription_id)
            .bind(u.status)
            .bind(u.plan)
            .bind(u.current_period_end)
            .bind(u.downgrade_at)
            .bind(u.event_type)
            .bind(u.clear_downgrade)
            .fetch_one(&self.pool)
            .await?)
    }

    /// Claim a webhook id. `false` = already processed (replay).
    pub async fn claim_billing_event(
        &self,
        webhook_id: &str,
        event_type: &str,
        account_id: Option<Uuid>,
        payload: &serde_json::Value,
    ) -> Result<bool> {
        let done = sqlx::query(
            "INSERT INTO mail_billing_events (webhook_id, type, account_id, payload) VALUES ($1, $2, $3, $4)
             ON CONFLICT (webhook_id) DO NOTHING",
        )
        .bind(webhook_id)
        .bind(event_type)
        .bind(account_id)
        .bind(sqlx::types::Json(payload))
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Undo a claim when applying the event failed, so Dodo's retry is processed.
    pub async fn release_billing_event(&self, webhook_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM mail_billing_events WHERE webhook_id = $1")
            .bind(webhook_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Accounts whose scheduled downgrade is due.
    pub async fn due_downgrades(&self) -> Result<Vec<Uuid>> {
        let rows: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT account_id FROM mail_billing_customers WHERE downgrade_at IS NOT NULL AND downgrade_at <= now()",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// Accounts on a metered (overage) plan with a Dodo customer, with the
    /// plan's included monthly volume.
    pub async fn metered_accounts(&self) -> Result<Vec<(Uuid, String, i64)>> {
        Ok(sqlx::query_as(
            "SELECT a.id, b.dodo_customer_id, COALESCE(p.emails_per_month, 0)
             FROM mail_accounts a
             JOIN mail_plans p ON p.code = a.plan
             JOIN mail_billing_customers b ON b.account_id = a.id
             WHERE p.overage_allowed AND b.dodo_customer_id IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Overage already queued/reported for a period, and the next sequence.
    pub async fn overage_reported(&self, account_id: Uuid, period: &str) -> Result<(i64, i32)> {
        let (sum, max_seq): (i64, i32) = sqlx::query_as(
            "SELECT COALESCE(sum(quantity), 0)::bigint, COALESCE(max(seq), 0)::int
             FROM mail_usage_reports WHERE account_id = $1 AND period = $2",
        )
        .bind(account_id)
        .bind(period)
        .fetch_one(&self.pool)
        .await?;
        Ok((sum, max_seq + 1))
    }

    pub async fn insert_usage_report(
        &self,
        account_id: Uuid,
        period: &str,
        seq: i32,
        quantity: i64,
    ) -> Result<String> {
        let event_id = format!("overage:{account_id}:{period}:{seq}");
        sqlx::query(
            "INSERT INTO mail_usage_reports (event_id, account_id, period, seq, quantity) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(&event_id)
        .bind(account_id)
        .bind(period)
        .bind(seq)
        .bind(quantity)
        .execute(&self.pool)
        .await?;
        Ok(event_id)
    }

    pub async fn pending_usage_reports(&self, limit: i64) -> Result<Vec<UsageReport>> {
        Ok(sqlx::query_as::<_, UsageReport>(
            "SELECT event_id, account_id, period, seq, quantity FROM mail_usage_reports
             WHERE reported_at IS NULL ORDER BY created_at LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn mark_usage_reports(
        &self,
        event_ids: &[String],
        error: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE mail_usage_reports
             SET reported_at = CASE WHEN $2::text IS NULL THEN now() ELSE reported_at END, last_error = $2
             WHERE event_id = ANY($1)",
        )
        .bind(event_ids)
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Usage-report totals for `GET /billing`.
    pub async fn usage_report_totals(&self, account_id: Uuid, period: &str) -> Result<(i64, i64)> {
        let (queued, reported): (i64, i64) = sqlx::query_as(
            "SELECT COALESCE(sum(quantity), 0)::bigint,
                    COALESCE(sum(quantity) FILTER (WHERE reported_at IS NOT NULL), 0)::bigint
             FROM mail_usage_reports WHERE account_id = $1 AND period = $2",
        )
        .bind(account_id)
        .bind(period)
        .fetch_one(&self.pool)
        .await?;
        Ok((queued, reported))
    }
}
