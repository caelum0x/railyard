//! Email rows: the table doubles as the send queue. Reads are scoped by
//! account; the queue worker claims across accounts.

use sqlx::types::Json;
use time::OffsetDateTime;
use uuid::Uuid;

use super::PgStore;
use crate::error::{CoreError, Result};
use crate::model::{Attachment, Email, EmailStatus, Tag};

const COLS: &str = "id, account_id, test, api_key_id, domain_id, from_address, to_addresses, cc, bcc, reply_to, \
    subject, html, text, headers, tags, attachments, message_id, status, pending_rcpts, scheduled_at, \
    raw_message, next_attempt_at, attempts, locked_at, last_error, sent_at, created_at, updated_at";

/// A validated email ready to be inserted.
pub struct NewEmailRow {
    pub id: Uuid,
    pub account_id: Uuid,
    pub test: bool,
    pub api_key_id: Option<Uuid>,
    pub domain_id: Option<Uuid>,
    pub from_address: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub reply_to: Vec<String>,
    pub subject: String,
    pub html: Option<String>,
    pub text: Option<String>,
    pub headers: serde_json::Map<String, serde_json::Value>,
    pub tags: Vec<Tag>,
    pub attachments: Vec<Attachment>,
    pub message_id: String,
    pub pending_rcpts: Vec<String>,
    pub scheduled_at: Option<OffsetDateTime>,
    /// Finished RFC 5322 bytes to send verbatim (SMTP submission); `None`
    /// for API sends, which are rendered from the structured columns.
    pub raw_message: Option<Vec<u8>>,
}

/// One page of the email list.
pub struct EmailPage {
    pub data: Vec<Email>,
    pub has_more: bool,
}

impl PgStore {
    pub async fn insert_email(&self, row: NewEmailRow) -> Result<Email> {
        let status = if row.scheduled_at.is_some() {
            "scheduled"
        } else {
            "queued"
        };
        let next_attempt_at = row.scheduled_at.unwrap_or_else(OffsetDateTime::now_utc);
        let sql = format!(
            "INSERT INTO mail_emails (id, account_id, test, api_key_id, domain_id, from_address, to_addresses, cc,
                bcc, reply_to, subject, html, text, headers, tags, attachments, message_id, status,
                pending_rcpts, scheduled_at, next_attempt_at, raw_message)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22)
             RETURNING {COLS}"
        );
        sqlx::query_as::<_, Email>(&sql)
            .bind(row.id)
            .bind(row.account_id)
            .bind(row.test)
            .bind(row.api_key_id)
            .bind(row.domain_id)
            .bind(&row.from_address)
            .bind(&row.to)
            .bind(&row.cc)
            .bind(&row.bcc)
            .bind(&row.reply_to)
            .bind(&row.subject)
            .bind(&row.html)
            .bind(&row.text)
            .bind(Json(&row.headers))
            .bind(Json(&row.tags))
            .bind(Json(&row.attachments))
            .bind(&row.message_id)
            .bind(status)
            .bind(&row.pending_rcpts)
            .bind(row.scheduled_at)
            .bind(next_attempt_at)
            .bind(&row.raw_message)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("email", e))
    }

    /// Unscoped lookup for internal callers (worker, inbound feedback).
    pub async fn email_by_id(&self, id: Uuid) -> Result<Email> {
        let sql = format!("SELECT {COLS} FROM mail_emails WHERE id = $1");
        sqlx::query_as::<_, Email>(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("email", e))
    }

    /// Account-scoped lookup: another tenant's email is a 404.
    pub async fn account_email(&self, account_id: Uuid, id: Uuid) -> Result<Email> {
        let sql = format!("SELECT {COLS} FROM mail_emails WHERE id = $1 AND account_id = $2");
        sqlx::query_as::<_, Email>(&sql)
            .bind(id)
            .bind(account_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("email", e))
    }

    /// Distinct `From` addresses (bare, lowercased) ever used on a domain, so
    /// the relay control plane can approve each one.
    pub async fn from_addresses_for_domain(&self, domain_id: Uuid) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT DISTINCT from_address FROM mail_emails WHERE domain_id = $1 AND test = false",
        )
        .bind(domain_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(f,)| crate::address::Mailbox::parse(&f).ok())
            .map(|m| m.address.to_ascii_lowercase())
            .collect())
    }

    /// Newest-first keyset pagination on `(created_at, id)` within an account.
    /// `test` = `Some(true|false)` keeps only test-mode or only live sends.
    pub async fn list_emails(
        &self,
        account_id: Uuid,
        limit: i64,
        after: Option<Uuid>,
        before: Option<Uuid>,
        test: Option<bool>,
    ) -> Result<EmailPage> {
        let anchor = match (after, before) {
            (Some(id), _) | (None, Some(id)) => Some(self.account_email(account_id, id).await?),
            (None, None) => None,
        };
        let sql = match (after.is_some(), before.is_some()) {
            (true, _) => format!(
                "SELECT {COLS} FROM mail_emails WHERE account_id = $4 AND (created_at, id) < ($2, $3)
                   AND ($5::boolean IS NULL OR test = $5)
                 ORDER BY created_at DESC, id DESC LIMIT $1"
            ),
            (false, true) => format!(
                "SELECT {COLS} FROM mail_emails WHERE account_id = $4 AND (created_at, id) > ($2, $3)
                   AND ($5::boolean IS NULL OR test = $5)
                 ORDER BY created_at DESC, id DESC LIMIT $1"
            ),
            (false, false) => format!(
                "SELECT {COLS} FROM mail_emails
                 WHERE account_id = $4 AND $2::timestamptz IS NULL AND $3::uuid IS NULL
                   AND ($5::boolean IS NULL OR test = $5)
                 ORDER BY created_at DESC, id DESC LIMIT $1"
            ),
        };
        let mut rows = sqlx::query_as::<_, Email>(&sql)
            .bind(limit + 1)
            .bind(anchor.as_ref().map(|e| e.created_at))
            .bind(anchor.as_ref().map(|e| e.id))
            .bind(account_id)
            .bind(test)
            .fetch_all(&self.pool)
            .await?;
        let has_more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        Ok(EmailPage {
            data: rows,
            has_more,
        })
    }

    /// Reschedule a not-yet-sent email of this account.
    pub async fn reschedule_email(
        &self,
        account_id: Uuid,
        id: Uuid,
        at: OffsetDateTime,
    ) -> Result<Email> {
        self.account_email(account_id, id).await?;
        let sql = format!(
            "UPDATE mail_emails SET scheduled_at = $2, next_attempt_at = $2, status = 'scheduled', updated_at = now()
             WHERE id = $1 AND status IN ('queued', 'scheduled', 'delivery_delayed') AND locked_at IS NULL
             RETURNING {COLS}"
        );
        sqlx::query_as::<_, Email>(&sql)
            .bind(id)
            .bind(at)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| CoreError::Conflict("This email can no longer be rescheduled.".into()))
    }

    /// Cancel a queued/scheduled email of this account.
    pub async fn cancel_email(&self, account_id: Uuid, id: Uuid) -> Result<Email> {
        self.account_email(account_id, id).await?;
        let sql = format!(
            "UPDATE mail_emails SET status = 'canceled', updated_at = now()
             WHERE id = $1 AND status IN ('queued', 'scheduled', 'delivery_delayed') AND locked_at IS NULL
             RETURNING {COLS}"
        );
        sqlx::query_as::<_, Email>(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| CoreError::Conflict("This email can no longer be canceled.".into()))
    }

    /// Claim up to `limit` due emails for this worker (`FOR UPDATE SKIP LOCKED`).
    /// Stale locks (>10 min) are reclaimed so a crashed worker cannot wedge a row.
    pub async fn claim_due_emails(&self, limit: i64) -> Result<Vec<Email>> {
        let sql = format!(
            "UPDATE mail_emails SET locked_at = now() WHERE id IN (
                SELECT id FROM mail_emails
                WHERE status IN ('queued', 'scheduled', 'delivery_delayed')
                  AND next_attempt_at <= now()
                  AND (locked_at IS NULL OR locked_at < now() - interval '10 minutes')
                ORDER BY next_attempt_at LIMIT $1 FOR UPDATE SKIP LOCKED
             ) RETURNING {COLS}"
        );
        Ok(sqlx::query_as::<_, Email>(&sql)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Finish one attempt: new status, remaining recipients, retry time.
    pub async fn finish_attempt(
        &self,
        id: Uuid,
        status: EmailStatus,
        pending_rcpts: &[String],
        next_attempt_at: Option<OffsetDateTime>,
        last_error: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE mail_emails SET status = $2, pending_rcpts = $3, attempts = attempts + 1,
                next_attempt_at = COALESCE($4, next_attempt_at), locked_at = NULL, last_error = $5,
                sent_at = CASE WHEN $2 IN ('sent', 'delivered') THEN COALESCE(sent_at, now()) ELSE sent_at END,
                updated_at = now()
             WHERE id = $1",
        )
        .bind(id)
        .bind(status.as_str())
        .bind(pending_rcpts)
        .bind(next_attempt_at)
        .bind(last_error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Set a post-send status (delivered/bounced/complained/opened/clicked).
    pub async fn set_email_status(&self, id: Uuid, status: EmailStatus) -> Result<()> {
        sqlx::query("UPDATE mail_emails SET status = $2, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(status.as_str())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Record one recipient's SMTP outcome.
    pub async fn insert_delivery(
        &self,
        email: &Email,
        r: &mail_types::RecipientResult,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO mail_deliveries (id, account_id, email_id, rcpt, code, enhanced, message, outcome, remote_host)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(Uuid::new_v4())
        .bind(email.account_id)
        .bind(email.id)
        .bind(&r.rcpt)
        .bind(r.code as i32)
        .bind(&r.enhanced)
        .bind(&r.message)
        .bind(format!("{:?}", r.outcome).to_ascii_lowercase())
        .bind(&r.remote_host)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
