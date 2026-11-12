//! Append-only audit log of key, domain, member, webhook and account changes.

use serde_json::Value;
use sqlx::types::Json;
use uuid::Uuid;

use super::PgStore;
use crate::account::{Actor, AuditEntry};
use crate::error::Result;

const COLS: &str =
    "id, account_id, actor_type, actor_id, actor_label, action, target_type, target_id, \
    detail, created_at";

/// One audited change.
pub struct AuditRecord<'a> {
    pub account_id: Uuid,
    pub actor: &'a Actor,
    /// `api_key.created`, `domain.verified`, `member.invited`, ...
    pub action: &'a str,
    pub target_type: &'a str,
    pub target_id: Option<String>,
    pub detail: Value,
}

/// One page of the audit log.
pub struct AuditPage {
    pub data: Vec<AuditEntry>,
    pub has_more: bool,
}

impl PgStore {
    pub async fn audit(&self, rec: AuditRecord<'_>) -> Result<AuditEntry> {
        let sql = format!(
            "INSERT INTO mail_audit_log (id, account_id, actor_type, actor_id, actor_label, action,
                target_type, target_id, detail)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING {COLS}"
        );
        Ok(sqlx::query_as::<_, AuditEntry>(&sql)
            .bind(Uuid::new_v4())
            .bind(rec.account_id)
            .bind(rec.actor.kind)
            .bind(&rec.actor.id)
            .bind(&rec.actor.label)
            .bind(rec.action)
            .bind(rec.target_type)
            .bind(rec.target_id)
            .bind(Json(rec.detail))
            .fetch_one(&self.pool)
            .await?)
    }

    /// Newest first, keyset-paginated on `(created_at, id)` via `before`.
    pub async fn list_audit(
        &self,
        account_id: Uuid,
        limit: i64,
        before: Option<Uuid>,
    ) -> Result<AuditPage> {
        let anchor: Option<AuditEntry> = match before {
            Some(id) => {
                let sql =
                    format!("SELECT {COLS} FROM mail_audit_log WHERE id = $1 AND account_id = $2");
                sqlx::query_as::<_, AuditEntry>(&sql)
                    .bind(id)
                    .bind(account_id)
                    .fetch_optional(&self.pool)
                    .await?
            }
            None => None,
        };
        let sql = format!(
            "SELECT {COLS} FROM mail_audit_log
             WHERE account_id = $1 AND ($3::timestamptz IS NULL OR (created_at, id) < ($3, $4))
             ORDER BY created_at DESC, id DESC LIMIT $2"
        );
        let mut rows = sqlx::query_as::<_, AuditEntry>(&sql)
            .bind(account_id)
            .bind(limit + 1)
            .bind(anchor.as_ref().map(|a| a.created_at))
            .bind(anchor.as_ref().map(|a| a.id))
            .fetch_all(&self.pool)
            .await?;
        let has_more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        Ok(AuditPage {
            data: rows,
            has_more,
        })
    }
}
