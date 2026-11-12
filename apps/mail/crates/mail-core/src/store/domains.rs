//! Sending-domain queries, scoped by account. A name may be registered by
//! several accounts while pending, but only one can hold it `verified`
//! (partial unique index `mail_domains_verified_name_idx`).

use sqlx::types::Json;
use uuid::Uuid;

use super::PgStore;
use crate::error::{CoreError, Result};
use crate::model::{DnsRecord, Domain};

const COLS: &str = "id, account_id, name, status, region, return_path, dkim_selector, dkim_private_key_pem, \
    dkim_public_key_b64, open_tracking, click_tracking, records, created_at, updated_at, verified_at";

/// Everything needed to insert a domain row.
pub struct NewDomainRow<'a> {
    pub account_id: Uuid,
    pub name: &'a str,
    pub region: &'a str,
    pub return_path: &'a str,
    pub dkim_selector: &'a str,
    pub private_key_pem: &'a str,
    pub public_key_b64: &'a str,
    pub open_tracking: bool,
    pub click_tracking: bool,
    pub records: &'a [DnsRecord],
}

impl PgStore {
    pub async fn insert_domain(&self, row: NewDomainRow<'_>) -> Result<Domain> {
        let sql = format!(
            "INSERT INTO mail_domains (id, account_id, name, region, return_path, dkim_selector,
                dkim_private_key_pem, dkim_public_key_b64, open_tracking, click_tracking, records)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING {COLS}"
        );
        sqlx::query_as::<_, Domain>(&sql)
            .bind(Uuid::new_v4())
            .bind(row.account_id)
            .bind(row.name)
            .bind(row.region)
            .bind(row.return_path)
            .bind(row.dkim_selector)
            .bind(row.private_key_pem)
            .bind(row.public_key_b64)
            .bind(row.open_tracking)
            .bind(row.click_tracking)
            .bind(Json(row.records))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| match &e {
                sqlx::Error::Database(db) if db.is_unique_violation() => CoreError::Conflict(
                    format!("The `{}` domain has been registered already.", row.name),
                ),
                _ => CoreError::from_sqlx("domain", e),
            })
    }

    /// Unscoped lookup for internal callers (the worker).
    pub async fn domain_by_id(&self, id: Uuid) -> Result<Domain> {
        let sql = format!("SELECT {COLS} FROM mail_domains WHERE id = $1");
        sqlx::query_as::<_, Domain>(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("domain", e))
    }

    /// Account-scoped lookup: another tenant's domain is a 404.
    pub async fn account_domain(&self, account_id: Uuid, id: Uuid) -> Result<Domain> {
        let sql = format!("SELECT {COLS} FROM mail_domains WHERE id = $1 AND account_id = $2");
        sqlx::query_as::<_, Domain>(&sql)
            .bind(id)
            .bind(account_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("domain", e))
    }

    /// The account's registration of `name`, if any.
    pub async fn domain_by_name(&self, account_id: Uuid, name: &str) -> Result<Option<Domain>> {
        let sql = format!("SELECT {COLS} FROM mail_domains WHERE account_id = $1 AND name = $2");
        Ok(sqlx::query_as::<_, Domain>(&sql)
            .bind(account_id)
            .bind(name.to_ascii_lowercase())
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn list_domains(&self, account_id: Uuid) -> Result<Vec<Domain>> {
        let sql = format!(
            "SELECT {COLS} FROM mail_domains WHERE account_id = $1 ORDER BY created_at DESC"
        );
        Ok(sqlx::query_as::<_, Domain>(&sql)
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn update_domain_tracking(
        &self,
        account_id: Uuid,
        id: Uuid,
        open_tracking: Option<bool>,
        click_tracking: Option<bool>,
    ) -> Result<Domain> {
        let sql = format!(
            "UPDATE mail_domains SET
                open_tracking = COALESCE($3, open_tracking),
                click_tracking = COALESCE($4, click_tracking),
                updated_at = now()
             WHERE id = $1 AND account_id = $2 RETURNING {COLS}"
        );
        sqlx::query_as::<_, Domain>(&sql)
            .bind(id)
            .bind(account_id)
            .bind(open_tracking)
            .bind(click_tracking)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("domain", e))
    }

    /// Replace the records to publish (e.g. after the relay control plane
    /// handed us its DKIM CNAME) without touching the verification status.
    pub async fn update_domain_records(&self, id: Uuid, records: &[DnsRecord]) -> Result<Domain> {
        let sql = format!(
            "UPDATE mail_domains SET records = $2, updated_at = now() WHERE id = $1 RETURNING {COLS}"
        );
        sqlx::query_as::<_, Domain>(&sql)
            .bind(id)
            .bind(Json(records))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("domain", e))
    }

    /// Persist a verification pass: per-record statuses and the roll-up.
    /// Becoming `verified` while another account already holds the name
    /// verified is a conflict.
    pub async fn update_domain_verification(
        &self,
        id: Uuid,
        status: &str,
        records: &[DnsRecord],
    ) -> Result<Domain> {
        let sql = format!(
            "UPDATE mail_domains SET status = $2, records = $3, updated_at = now(),
                verified_at = CASE WHEN $2 = 'verified' THEN COALESCE(verified_at, now()) ELSE verified_at END
             WHERE id = $1 RETURNING {COLS}"
        );
        sqlx::query_as::<_, Domain>(&sql)
            .bind(id)
            .bind(status)
            .bind(Json(records))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| match &e {
                sqlx::Error::Database(db) if db.is_unique_violation() => CoreError::Conflict(
                    "This domain is already verified by another account.".into(),
                ),
                _ => CoreError::from_sqlx("domain", e),
            })
    }

    pub async fn delete_domain(&self, account_id: Uuid, id: Uuid) -> Result<()> {
        let done = sqlx::query("DELETE FROM mail_domains WHERE id = $1 AND account_id = $2")
            .bind(id)
            .bind(account_id)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(CoreError::NotFound { kind: "domain" });
        }
        Ok(())
    }
}
