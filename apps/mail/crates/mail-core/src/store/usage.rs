//! Per-account daily usage counters (`mail_usage`). The billing agent reads
//! these; the enqueue path writes them.

use time::Date;
use uuid::Uuid;

use super::PgStore;
use crate::account::UsageDay;
use crate::error::Result;

/// Totals over a date range.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct UsageTotals {
    pub emails_sent: i64,
    pub emails_test: i64,
    pub recipients: i64,
}

impl PgStore {
    /// Count one accepted send. Real sends bump `emails_sent` and
    /// `recipients`; test sends only bump `emails_test`.
    pub async fn bump_usage(&self, account_id: Uuid, test: bool, recipients: i64) -> Result<()> {
        let (sent, test_n, rcpts) = if test {
            (0i64, 1i64, 0i64)
        } else {
            (1, 0, recipients)
        };
        sqlx::query(
            "INSERT INTO mail_usage (account_id, day, emails_sent, emails_test, recipients)
             VALUES ($1, (now() AT TIME ZONE 'UTC')::date, $2, $3, $4)
             ON CONFLICT (account_id, day) DO UPDATE SET
                emails_sent = mail_usage.emails_sent + EXCLUDED.emails_sent,
                emails_test = mail_usage.emails_test + EXCLUDED.emails_test,
                recipients  = mail_usage.recipients + EXCLUDED.recipients,
                updated_at  = now()",
        )
        .bind(account_id)
        .bind(sent)
        .bind(test_n)
        .bind(rcpts)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Daily rows in `[from, to]`, oldest first.
    pub async fn usage_days(
        &self,
        account_id: Uuid,
        from: Date,
        to: Date,
    ) -> Result<Vec<UsageDay>> {
        Ok(sqlx::query_as::<_, UsageDay>(
            "SELECT day, emails_sent, emails_test, recipients FROM mail_usage
             WHERE account_id = $1 AND day BETWEEN $2 AND $3 ORDER BY day",
        )
        .bind(account_id)
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Sums over `[from, to]`.
    pub async fn usage_totals(
        &self,
        account_id: Uuid,
        from: Date,
        to: Date,
    ) -> Result<UsageTotals> {
        Ok(sqlx::query_as::<_, UsageTotals>(
            "SELECT COALESCE(sum(emails_sent), 0)::bigint AS emails_sent,
                    COALESCE(sum(emails_test), 0)::bigint AS emails_test,
                    COALESCE(sum(recipients), 0)::bigint AS recipients
             FROM mail_usage WHERE account_id = $1 AND day BETWEEN $2 AND $3",
        )
        .bind(account_id)
        .bind(from)
        .bind(to)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Real emails accepted today and this calendar month (UTC), for limits.
    pub async fn usage_today_and_month(&self, account_id: Uuid) -> Result<(i64, i64)> {
        let (today, month): (i64, i64) = sqlx::query_as(
            "SELECT
               COALESCE(sum(emails_sent) FILTER (WHERE day = (now() AT TIME ZONE 'UTC')::date), 0)::bigint,
               COALESCE(sum(emails_sent), 0)::bigint
             FROM mail_usage
             WHERE account_id = $1 AND day >= date_trunc('month', now() AT TIME ZONE 'UTC')::date",
        )
        .bind(account_id)
        .fetch_one(&self.pool)
        .await?;
        Ok((today, month))
    }
}
