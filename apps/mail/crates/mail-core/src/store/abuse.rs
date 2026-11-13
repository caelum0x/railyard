//! Abuse-control queries: counters behind the send policy (hourly volume,
//! per-domain warm-up, team addresses), rolling reputation stats, signup
//! throttles, account-level events and operator alerts.

use serde_json::Value;
use sqlx::types::Json;
use time::OffsetDateTime;
use uuid::Uuid;

use super::PgStore;
use crate::error::Result;
use crate::model::MailEvent;

/// Bounce / complaint counts over a rolling window, real sends only.
#[derive(Debug, Clone, Copy, Default, sqlx::FromRow, serde::Serialize)]
pub struct ReputationStats {
    /// Emails handed to a transport in the window (sent, delivered, bounced, ...).
    pub total: i64,
    pub bounced: i64,
    pub complained: i64,
}

impl ReputationStats {
    pub fn bounce_rate(&self) -> f64 {
        rate(self.bounced, self.total)
    }

    pub fn complaint_rate(&self) -> f64 {
        rate(self.complained, self.total)
    }
}

fn rate(part: i64, total: i64) -> f64 {
    if total <= 0 {
        0.0
    } else {
        part as f64 / total as f64
    }
}

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct AbuseAlert {
    pub id: Uuid,
    pub account_id: Option<Uuid>,
    pub kind: String,
    pub severity: String,
    pub detail: Json<Value>,
    pub created_at: OffsetDateTime,
    pub delivered_at: Option<OffsetDateTime>,
    pub acknowledged_at: Option<OffsetDateTime>,
}

const ALERT_COLS: &str =
    "id, account_id, kind, severity, detail, created_at, delivered_at, acknowledged_at";

impl PgStore {
    /// Lowercased addresses of the account's members (sandbox recipients).
    pub async fn member_emails(&self, account_id: Uuid) -> Result<Vec<String>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT lower(email) FROM mail_account_members WHERE account_id = $1")
                .bind(account_id)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(e,)| e).collect())
    }

    pub async fn count_verified_domains(&self, account_id: Uuid) -> Result<i64> {
        let (n,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM mail_domains WHERE account_id = $1 AND status = 'verified'",
        )
        .bind(account_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Names of the account's verified domains (trusted link targets).
    pub async fn verified_domain_names(&self, account_id: Uuid) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM mail_domains WHERE account_id = $1 AND status = 'verified'",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(n,)| n).collect())
    }

    pub async fn count_domains(&self, account_id: Uuid) -> Result<i64> {
        let (n,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM mail_domains WHERE account_id = $1")
                .bind(account_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(n)
    }

    pub async fn count_webhooks(&self, account_id: Uuid) -> Result<i64> {
        let (n,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM mail_webhook_endpoints WHERE account_id = $1")
                .bind(account_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(n)
    }

    /// Real emails accepted in the last hour.
    pub async fn emails_last_hour(&self, account_id: Uuid) -> Result<i64> {
        let (n,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM mail_emails
             WHERE account_id = $1 AND test = false AND created_at > now() - interval '1 hour'",
        )
        .bind(account_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Real emails accepted today (UTC) from one domain (warm-up cap).
    pub async fn domain_sent_today(&self, domain_id: Uuid) -> Result<i64> {
        let (n,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM mail_emails
             WHERE domain_id = $1 AND test = false
               AND created_at >= date_trunc('day', now() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC'",
        )
        .bind(domain_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Rolling-window outcome counts for one account (real sends only).
    pub async fn reputation(&self, account_id: Uuid, window_hours: i64) -> Result<ReputationStats> {
        Ok(sqlx::query_as::<_, ReputationStats>(
            "SELECT
               (SELECT count(*) FROM mail_emails
                 WHERE account_id = $1 AND test = false
                   AND created_at > now() - make_interval(hours => $2::int)
                   AND status IN ('sent','delivered','bounced','complained','opened','clicked','delivery_delayed'))::bigint AS total,
               (SELECT count(DISTINCT email_id) FROM mail_events
                 WHERE account_id = $1 AND type = 'email.bounced'
                   AND created_at > now() - make_interval(hours => $2::int)
                   AND NOT (payload ? 'test'))::bigint AS bounced,
               (SELECT count(DISTINCT email_id) FROM mail_events
                 WHERE account_id = $1 AND type = 'email.complained'
                   AND created_at > now() - make_interval(hours => $2::int)
                   AND NOT (payload ? 'test'))::bigint AS complained",
        )
        .bind(account_id)
        .bind(window_hours)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Fixed-window counter. Returns `true` when this hit is within `limit`.
    pub async fn throttle_hit(&self, bucket: &str, window_secs: i64, limit: i64) -> Result<bool> {
        let (count,): (i32,) = sqlx::query_as(
            "INSERT INTO mail_throttles (bucket, window_start, count)
             VALUES ($1, to_timestamp(floor(extract(epoch FROM now()) / $2) * $2), 1)
             ON CONFLICT (bucket, window_start) DO UPDATE SET count = mail_throttles.count + 1
             RETURNING count",
        )
        .bind(bucket)
        .bind(window_secs as f64)
        .fetch_one(&self.pool)
        .await?;
        Ok(count as i64 <= limit)
    }

    /// Append an account-level event (no email) and return it.
    pub async fn insert_account_event(
        &self,
        account_id: Uuid,
        event_type: &str,
        payload: &Value,
    ) -> Result<MailEvent> {
        Ok(sqlx::query_as::<_, MailEvent>(
            "INSERT INTO mail_events (id, account_id, email_id, type, payload) VALUES ($1, $2, NULL, $3, $4)
             RETURNING id, account_id, email_id, type, payload, created_at",
        )
        .bind(Uuid::new_v4())
        .bind(account_id)
        .bind(event_type)
        .bind(Json(payload))
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn insert_alert(
        &self,
        account_id: Option<Uuid>,
        kind: &str,
        severity: &str,
        detail: &Value,
    ) -> Result<AbuseAlert> {
        let sql = format!(
            "INSERT INTO mail_abuse_alerts (id, account_id, kind, severity, detail) VALUES ($1, $2, $3, $4, $5)
             RETURNING {ALERT_COLS}"
        );
        Ok(sqlx::query_as::<_, AbuseAlert>(&sql)
            .bind(Uuid::new_v4())
            .bind(account_id)
            .bind(kind)
            .bind(severity)
            .bind(Json(detail))
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn undelivered_alerts(&self, limit: i64) -> Result<Vec<AbuseAlert>> {
        let sql = format!(
            "SELECT {ALERT_COLS} FROM mail_abuse_alerts WHERE delivered_at IS NULL ORDER BY created_at LIMIT $1"
        );
        Ok(sqlx::query_as::<_, AbuseAlert>(&sql)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn mark_alert_delivered(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE mail_abuse_alerts SET delivered_at = now() WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn acknowledge_alert(&self, id: Uuid) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE mail_abuse_alerts SET acknowledged_at = COALESCE(acknowledged_at, now()) WHERE id = $1",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn list_alerts(&self, limit: i64, open_only: bool) -> Result<Vec<AbuseAlert>> {
        let sql = format!(
            "SELECT {ALERT_COLS} FROM mail_abuse_alerts
             WHERE ($2 = false OR acknowledged_at IS NULL) ORDER BY created_at DESC LIMIT $1"
        );
        Ok(sqlx::query_as::<_, AbuseAlert>(&sql)
            .bind(limit)
            .bind(open_only)
            .fetch_all(&self.pool)
            .await?)
    }
}
