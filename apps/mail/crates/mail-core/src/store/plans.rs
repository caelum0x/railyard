//! `mail_plans` queries and the account ↔ plan link.

use uuid::Uuid;

use super::PgStore;
use crate::account::Account;
use crate::error::{CoreError, Result};
use crate::plan::Plan;

const PLAN_COLS: &str = "code, name, price_cents, currency, emails_per_month, emails_per_day, emails_per_hour, \
    max_domains, max_webhooks, max_message_bytes, overage_allowed, overage_cents_per_1000, dodo_product_id, \
    sort_order, public, requires_prepaid_balance";

impl PgStore {
    pub async fn plan_by_code(&self, code: &str) -> Result<Option<Plan>> {
        let sql = format!("SELECT {PLAN_COLS} FROM mail_plans WHERE code = $1");
        Ok(sqlx::query_as::<_, Plan>(&sql)
            .bind(code)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// The plan an account is on; an unknown code caps nothing (logged).
    pub async fn plan_for_account(&self, account: &Account) -> Result<Plan> {
        match self.plan_by_code(&account.plan).await? {
            Some(p) => Ok(p),
            None => {
                tracing::warn!(account = %account.id, plan = %account.plan, "account references an unknown plan; no caps applied");
                Ok(Plan::unlimited(&account.plan))
            }
        }
    }

    pub async fn plan_by_product(&self, dodo_product_id: &str) -> Result<Option<Plan>> {
        let sql = format!("SELECT {PLAN_COLS} FROM mail_plans WHERE dodo_product_id = $1");
        Ok(sqlx::query_as::<_, Plan>(&sql)
            .bind(dodo_product_id)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn list_plans(&self, public_only: bool) -> Result<Vec<Plan>> {
        let sql = format!(
            "SELECT {PLAN_COLS} FROM mail_plans WHERE ($1 = false OR public) ORDER BY sort_order, code"
        );
        Ok(sqlx::query_as::<_, Plan>(&sql)
            .bind(public_only)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Bind a Dodo product to a plan (from `DODO_PRODUCT_<PLAN>` at boot).
    pub async fn set_plan_product(&self, code: &str, dodo_product_id: &str) -> Result<()> {
        let done = sqlx::query(
            "UPDATE mail_plans SET dodo_product_id = $2, updated_at = now() WHERE code = $1",
        )
        .bind(code)
        .bind(dodo_product_id)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(CoreError::NotFound { kind: "plan" });
        }
        Ok(())
    }

    /// Move an account to a plan (billing webhook, admin override).
    pub async fn set_account_plan(&self, account_id: Uuid, plan: &str) -> Result<Account> {
        self.plan_by_code(plan)
            .await?
            .ok_or(CoreError::NotFound { kind: "plan" })?;
        let sql = format!(
            "UPDATE mail_accounts SET plan = $2, updated_at = now() WHERE id = $1 RETURNING {}",
            super::accounts::ACCOUNT_COLS
        );
        sqlx::query_as::<_, Account>(&sql)
            .bind(account_id)
            .bind(plan)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("account", e))
    }
}
