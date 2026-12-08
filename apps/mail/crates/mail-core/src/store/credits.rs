//! Prepaid send-credit balances for the pay-as-you-go plan (SCR-1):
//! `mail_credit_balances` is the balance every send on that plan debits;
//! `mail_credit_topups` is the record of each purchase, keyed by a
//! caller-supplied `request_id` so the checkout's own metadata, the Dodo
//! webhook and the return-URL confirm call can never double-credit the same
//! purchase.

use time::OffsetDateTime;
use uuid::Uuid;

use super::PgStore;
use crate::error::Result;

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct CreditTopup {
    pub id: Uuid,
    pub account_id: Uuid,
    pub request_id: String,
    pub amount_cents: i32,
    pub credit_millicents: i64,
    pub status: String,
    pub checkout_session_id: Option<String>,
    pub dodo_payment_id: Option<String>,
    pub created_at: OffsetDateTime,
    pub paid_at: Option<OffsetDateTime>,
}

const TOPUP_COLS: &str = "id, account_id, request_id, amount_cents, credit_millicents, status, \
    checkout_session_id, dodo_payment_id, created_at, paid_at";

impl PgStore {
    /// The account's current send-credit balance, in millicents. `0` for an
    /// account that has never had a balance row.
    pub async fn credit_balance_millicents(&self, account_id: Uuid) -> Result<i64> {
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT balance_millicents FROM mail_credit_balances WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map_or(0, |(balance,)| balance))
    }

    /// Atomically debits `cost_millicents` if the balance covers it. `false`
    /// when it does not (nothing is changed).
    pub async fn consume_credits(&self, account_id: Uuid, cost_millicents: i64) -> Result<bool> {
        if cost_millicents <= 0 {
            return Ok(true);
        }
        let done = sqlx::query(
            "UPDATE mail_credit_balances SET balance_millicents = balance_millicents - $2, updated_at = now() \
             WHERE account_id = $1 AND balance_millicents >= $2",
        )
        .bind(account_id)
        .bind(cost_millicents)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Records a pending top-up purchase (before redirecting to checkout).
    pub async fn create_credit_topup(
        &self,
        account_id: Uuid,
        request_id: &str,
        amount_cents: i32,
        credit_millicents: i64,
        checkout_session_id: &str,
    ) -> Result<CreditTopup> {
        let sql = format!(
            "INSERT INTO mail_credit_topups (account_id, request_id, amount_cents, credit_millicents, checkout_session_id) \
             VALUES ($1, $2, $3, $4, $5) RETURNING {TOPUP_COLS}"
        );
        Ok(sqlx::query_as::<_, CreditTopup>(&sql)
            .bind(account_id)
            .bind(request_id)
            .bind(amount_cents)
            .bind(credit_millicents)
            .bind(checkout_session_id)
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn credit_topup_by_request(
        &self,
        account_id: Uuid,
        request_id: &str,
    ) -> Result<Option<CreditTopup>> {
        let sql = format!(
            "SELECT {TOPUP_COLS} FROM mail_credit_topups WHERE account_id = $1 AND request_id = $2"
        );
        Ok(sqlx::query_as::<_, CreditTopup>(&sql)
            .bind(account_id)
            .bind(request_id)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Credits a pending top-up exactly once. `false` when it was already
    /// paid (or does not exist) — the caller treats either as a no-op.
    pub async fn credit_topup_paid(
        &self,
        account_id: Uuid,
        request_id: &str,
        dodo_payment_id: Option<&str>,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let paid: Option<(i64,)> = sqlx::query_as(
            "UPDATE mail_credit_topups SET status = 'paid', paid_at = now(), \
                dodo_payment_id = COALESCE($3, dodo_payment_id) \
             WHERE account_id = $1 AND request_id = $2 AND status = 'pending' \
             RETURNING credit_millicents",
        )
        .bind(account_id)
        .bind(request_id)
        .bind(dodo_payment_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((credit_millicents,)) = paid else {
            tx.rollback().await?;
            return Ok(false);
        };
        sqlx::query(
            "INSERT INTO mail_credit_balances (account_id, balance_millicents) VALUES ($1, $2) \
             ON CONFLICT (account_id) DO UPDATE SET \
                balance_millicents = mail_credit_balances.balance_millicents + EXCLUDED.balance_millicents, \
                updated_at = now()",
        )
        .bind(account_id)
        .bind(credit_millicents)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Find the account and request id behind a Dodo checkout session, for
    /// the webhook (which only carries Dodo ids, not our metadata, on some
    /// event types).
    pub async fn credit_topup_by_session(
        &self,
        checkout_session_id: &str,
    ) -> Result<Option<CreditTopup>> {
        let sql =
            format!("SELECT {TOPUP_COLS} FROM mail_credit_topups WHERE checkout_session_id = $1");
        Ok(sqlx::query_as::<_, CreditTopup>(&sql)
            .bind(checkout_session_id)
            .fetch_optional(&self.pool)
            .await?)
    }
}
