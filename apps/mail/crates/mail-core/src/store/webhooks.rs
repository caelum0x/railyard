//! Webhook endpoints, the event log, and the delivery outbox. Endpoints and
//! events belong to an account; the delivery worker claims across accounts.

use serde_json::Value;
use sqlx::types::Json;
use time::OffsetDateTime;
use uuid::Uuid;

use super::PgStore;
use crate::error::{CoreError, Result};
use crate::model::{MailEvent, WebhookDelivery, WebhookDeliveryLog, WebhookEndpoint};

const EP_COLS: &str = "id, account_id, url, events, secret, status, created_at, updated_at";
const DL_COLS: &str =
    "id, account_id, endpoint_id, event_id, payload, status, attempts, next_attempt_at, \
    last_status, last_error, created_at";
const EV_COLS: &str = "id, account_id, email_id, type, payload, created_at";
/// Delivery log row: delivery ⋈ event ⋈ endpoint, no payload (it can be large).
const LOG_COLS: &str =
    "d.id, d.endpoint_id, w.url AS endpoint_url, d.event_id, e.type AS event_type, \
    e.email_id, d.status, d.attempts, d.last_status, d.last_error, d.next_attempt_at, \
    d.delivered_at, d.created_at";
const LOG_FROM: &str = "mail_webhook_deliveries d \
    JOIN mail_events e ON e.id = d.event_id \
    JOIN mail_webhook_endpoints w ON w.id = d.endpoint_id";

/// Fields a `PATCH /webhooks/{id}` may change.
#[derive(Default)]
pub struct WebhookPatch {
    pub url: Option<String>,
    pub events: Option<Vec<String>>,
    pub status: Option<String>,
}

impl PgStore {
    pub async fn insert_webhook(
        &self,
        account_id: Uuid,
        url: &str,
        events: &[String],
        secret: &str,
    ) -> Result<WebhookEndpoint> {
        let sql = format!(
            "INSERT INTO mail_webhook_endpoints (id, account_id, url, events, secret)
             VALUES ($1, $2, $3, $4, $5) RETURNING {EP_COLS}"
        );
        Ok(sqlx::query_as::<_, WebhookEndpoint>(&sql)
            .bind(Uuid::new_v4())
            .bind(account_id)
            .bind(url)
            .bind(events)
            .bind(secret)
            .fetch_one(&self.pool)
            .await?)
    }

    /// Unscoped lookup for the delivery worker.
    pub async fn webhook_by_id(&self, id: Uuid) -> Result<WebhookEndpoint> {
        let sql = format!("SELECT {EP_COLS} FROM mail_webhook_endpoints WHERE id = $1");
        sqlx::query_as::<_, WebhookEndpoint>(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("webhook", e))
    }

    /// Account-scoped lookup: another tenant's endpoint is a 404.
    pub async fn account_webhook(&self, account_id: Uuid, id: Uuid) -> Result<WebhookEndpoint> {
        let sql = format!(
            "SELECT {EP_COLS} FROM mail_webhook_endpoints WHERE id = $1 AND account_id = $2"
        );
        sqlx::query_as::<_, WebhookEndpoint>(&sql)
            .bind(id)
            .bind(account_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("webhook", e))
    }

    pub async fn list_webhooks(&self, account_id: Uuid) -> Result<Vec<WebhookEndpoint>> {
        let sql = format!(
            "SELECT {EP_COLS} FROM mail_webhook_endpoints WHERE account_id = $1 ORDER BY created_at DESC"
        );
        Ok(sqlx::query_as::<_, WebhookEndpoint>(&sql)
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn update_webhook(
        &self,
        account_id: Uuid,
        id: Uuid,
        patch: WebhookPatch,
    ) -> Result<WebhookEndpoint> {
        let sql = format!(
            "UPDATE mail_webhook_endpoints SET url = COALESCE($3, url), events = COALESCE($4, events),
                status = COALESCE($5, status), updated_at = now()
             WHERE id = $1 AND account_id = $2 RETURNING {EP_COLS}"
        );
        sqlx::query_as::<_, WebhookEndpoint>(&sql)
            .bind(id)
            .bind(account_id)
            .bind(patch.url)
            .bind(patch.events)
            .bind(patch.status)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("webhook", e))
    }

    pub async fn delete_webhook(&self, account_id: Uuid, id: Uuid) -> Result<()> {
        let done =
            sqlx::query("DELETE FROM mail_webhook_endpoints WHERE id = $1 AND account_id = $2")
                .bind(id)
                .bind(account_id)
                .execute(&self.pool)
                .await?;
        if done.rows_affected() == 0 {
            return Err(CoreError::NotFound { kind: "webhook" });
        }
        Ok(())
    }

    /// Enabled endpoints of one account subscribed to `event_type`.
    pub async fn webhooks_for_event(
        &self,
        account_id: Uuid,
        event_type: &str,
    ) -> Result<Vec<WebhookEndpoint>> {
        let sql = format!(
            "SELECT {EP_COLS} FROM mail_webhook_endpoints
             WHERE account_id = $1 AND status = 'enabled' AND $2 = ANY(events)"
        );
        Ok(sqlx::query_as::<_, WebhookEndpoint>(&sql)
            .bind(account_id)
            .bind(event_type)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Append to the event log.
    pub async fn insert_event(
        &self,
        account_id: Uuid,
        email_id: Uuid,
        event_type: &str,
        payload: &Value,
    ) -> Result<MailEvent> {
        let sql = format!(
            "INSERT INTO mail_events (id, account_id, email_id, type, payload) VALUES ($1, $2, $3, $4, $5)
             RETURNING {EV_COLS}"
        );
        Ok(sqlx::query_as::<_, MailEvent>(&sql)
            .bind(Uuid::new_v4())
            .bind(account_id)
            .bind(email_id)
            .bind(event_type)
            .bind(Json(payload))
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn list_events(&self, email_id: Uuid) -> Result<Vec<MailEvent>> {
        let sql =
            format!("SELECT {EV_COLS} FROM mail_events WHERE email_id = $1 ORDER BY created_at");
        Ok(sqlx::query_as::<_, MailEvent>(&sql)
            .bind(email_id)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Account-scoped event history of one email, oldest first. The caller
    /// checks the email belongs to the account; the predicate here is a
    /// second guard so a foreign id can never leak rows.
    pub async fn list_account_events(
        &self,
        account_id: Uuid,
        email_id: Uuid,
    ) -> Result<Vec<MailEvent>> {
        let sql = format!(
            "SELECT {EV_COLS} FROM mail_events WHERE account_id = $1 AND email_id = $2
             ORDER BY created_at, id"
        );
        Ok(sqlx::query_as::<_, MailEvent>(&sql)
            .bind(account_id)
            .bind(email_id)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Delivery log for every webhook fired by one email (newest first).
    pub async fn webhook_deliveries_for_email(
        &self,
        account_id: Uuid,
        email_id: Uuid,
        limit: i64,
    ) -> Result<Vec<WebhookDeliveryLog>> {
        let sql = format!(
            "SELECT {LOG_COLS} FROM {LOG_FROM}
             WHERE d.account_id = $1 AND e.email_id = $2
             ORDER BY d.created_at DESC, d.id DESC LIMIT $3"
        );
        Ok(sqlx::query_as::<_, WebhookDeliveryLog>(&sql)
            .bind(account_id)
            .bind(email_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Delivery log of one endpoint (newest first).
    pub async fn webhook_deliveries_for_endpoint(
        &self,
        account_id: Uuid,
        endpoint_id: Uuid,
        limit: i64,
    ) -> Result<Vec<WebhookDeliveryLog>> {
        let sql = format!(
            "SELECT {LOG_COLS} FROM {LOG_FROM}
             WHERE d.account_id = $1 AND d.endpoint_id = $2
             ORDER BY d.created_at DESC, d.id DESC LIMIT $3"
        );
        Ok(sqlx::query_as::<_, WebhookDeliveryLog>(&sql)
            .bind(account_id)
            .bind(endpoint_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn enqueue_webhook_delivery(
        &self,
        endpoint: &WebhookEndpoint,
        event_id: Uuid,
        payload: &Value,
    ) -> Result<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO mail_webhook_deliveries (id, account_id, endpoint_id, event_id, payload)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(endpoint.account_id)
        .bind(endpoint.id)
        .bind(event_id)
        .bind(Json(payload))
        .execute(&self.pool)
        .await?;
        Ok(id)
    }

    /// Claim due webhook deliveries (`FOR UPDATE SKIP LOCKED`).
    pub async fn claim_due_webhook_deliveries(&self, limit: i64) -> Result<Vec<WebhookDelivery>> {
        let sql = format!(
            "UPDATE mail_webhook_deliveries SET locked_at = now() WHERE id IN (
                SELECT id FROM mail_webhook_deliveries
                WHERE status = 'pending' AND next_attempt_at <= now()
                  AND (locked_at IS NULL OR locked_at < now() - interval '5 minutes')
                ORDER BY next_attempt_at LIMIT $1 FOR UPDATE SKIP LOCKED
             ) RETURNING {DL_COLS}"
        );
        Ok(sqlx::query_as::<_, WebhookDelivery>(&sql)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn finish_webhook_delivery(
        &self,
        id: Uuid,
        status: &str,
        http_status: Option<i32>,
        error: Option<&str>,
        next_attempt_at: Option<OffsetDateTime>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE mail_webhook_deliveries SET status = $2, attempts = attempts + 1, last_status = $3,
                last_error = $4, next_attempt_at = COALESCE($5, next_attempt_at), locked_at = NULL,
                delivered_at = CASE WHEN $2 = 'delivered' THEN now() ELSE delivered_at END
             WHERE id = $1",
        )
        .bind(id)
        .bind(status)
        .bind(http_status)
        .bind(error)
        .bind(next_attempt_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
