//! Domain records as stored in Postgres, plus the small value types they embed.

use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use time::OffsetDateTime;
use uuid::Uuid;

/// Resend-compatible `last_event` / status values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmailStatus {
    Queued,
    Scheduled,
    Sent,
    Delivered,
    DeliveryDelayed,
    Bounced,
    Complained,
    Failed,
    Canceled,
    Opened,
    Clicked,
    /// Every recipient was on a suppression list; nothing was sent.
    Suppressed,
}

impl EmailStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Scheduled => "scheduled",
            Self::Sent => "sent",
            Self::Delivered => "delivered",
            Self::DeliveryDelayed => "delivery_delayed",
            Self::Bounced => "bounced",
            Self::Complained => "complained",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Opened => "opened",
            Self::Clicked => "clicked",
            Self::Suppressed => "suppressed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "queued" => Self::Queued,
            "scheduled" => Self::Scheduled,
            "sent" => Self::Sent,
            "delivered" => Self::Delivered,
            "delivery_delayed" => Self::DeliveryDelayed,
            "bounced" => Self::Bounced,
            "complained" => Self::Complained,
            "failed" => Self::Failed,
            "canceled" => Self::Canceled,
            "opened" => Self::Opened,
            "clicked" => Self::Clicked,
            "suppressed" => Self::Suppressed,
            _ => return None,
        })
    }

    /// Statuses the queue worker picks up.
    pub fn is_queued(self) -> bool {
        matches!(self, Self::Queued | Self::Scheduled | Self::DeliveryDelayed)
    }
}

/// `{ "name": ..., "value": ... }` metadata pair (Resend shape).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub value: String,
}

/// A base64 attachment as stored (content kept base64 to avoid re-encoding).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub filename: String,
    pub content: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub cid: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Email {
    pub id: Uuid,
    pub account_id: Uuid,
    /// Sent with a test key: simulated delivery, never leaves the system.
    pub test: bool,
    pub api_key_id: Option<Uuid>,
    pub domain_id: Option<Uuid>,
    pub from_address: String,
    pub to_addresses: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub reply_to: Vec<String>,
    pub subject: String,
    pub html: Option<String>,
    pub text: Option<String>,
    pub headers: Json<serde_json::Map<String, serde_json::Value>>,
    pub tags: Json<Vec<Tag>>,
    pub attachments: Json<Vec<Attachment>>,
    pub message_id: String,
    pub status: String,
    pub pending_rcpts: Vec<String>,
    pub scheduled_at: Option<OffsetDateTime>,
    /// Set for messages submitted as finished RFC 5322 bytes (`enqueue_raw`);
    /// the worker signs and sends these verbatim.
    pub raw_message: Option<Vec<u8>>,
    pub next_attempt_at: OffsetDateTime,
    pub attempts: i32,
    pub locked_at: Option<OffsetDateTime>,
    pub last_error: Option<String>,
    pub sent_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

impl Email {
    pub fn status(&self) -> EmailStatus {
        EmailStatus::parse(&self.status).unwrap_or(EmailStatus::Failed)
    }

    /// Tags as a flat `{name: value}` object (webhook payload shape).
    pub fn tags_object(&self) -> serde_json::Value {
        let map: serde_json::Map<String, serde_json::Value> = self
            .tags
            .0
            .iter()
            .map(|t| (t.name.clone(), serde_json::Value::String(t.value.clone())))
            .collect();
        serde_json::Value::Object(map)
    }
}

/// One DNS record a customer must publish (Resend `records[]` shape).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsRecord {
    pub record: String,
    pub name: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub ttl: String,
    pub status: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u16>,
    /// What the record is for, in plain words (shown next to the record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Domain {
    pub id: Uuid,
    pub account_id: Uuid,
    pub name: String,
    pub status: String,
    pub region: String,
    pub return_path: String,
    pub dkim_selector: String,
    pub dkim_private_key_pem: String,
    pub dkim_public_key_b64: String,
    pub open_tracking: bool,
    pub click_tracking: bool,
    pub records: Json<Vec<DnsRecord>>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub verified_at: Option<OffsetDateTime>,
}

impl Domain {
    pub fn is_verified(&self) -> bool {
        self.status == "verified"
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ApiKey {
    pub id: Uuid,
    pub account_id: Uuid,
    pub name: String,
    pub key_hash: String,
    pub key_prefix: String,
    pub permission: String,
    pub domain_id: Option<Uuid>,
    /// `sk_test_` keys: sends are simulated and never delivered.
    pub is_test: bool,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
    pub revoked_at: Option<OffsetDateTime>,
}

impl ApiKey {
    pub fn is_full_access(&self) -> bool {
        self.permission == "full_access"
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Suppression {
    pub account_id: Uuid,
    pub address: String,
    pub reason: String,
    pub source_email_id: Option<Uuid>,
    pub detail: Option<String>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WebhookEndpoint {
    pub id: Uuid,
    pub account_id: Uuid,
    pub url: String,
    pub events: Vec<String>,
    pub secret: String,
    pub status: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WebhookDelivery {
    pub id: Uuid,
    pub account_id: Uuid,
    pub endpoint_id: Uuid,
    pub event_id: Uuid,
    pub payload: Json<serde_json::Value>,
    pub status: String,
    pub attempts: i32,
    pub next_attempt_at: OffsetDateTime,
    pub last_status: Option<i32>,
    pub last_error: Option<String>,
    pub created_at: OffsetDateTime,
}

/// One webhook delivery joined with its event and endpoint, for the
/// customer-facing delivery log (`GET /emails/{id}/webhook-deliveries`,
/// `GET /webhooks/{id}/deliveries`).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WebhookDeliveryLog {
    pub id: Uuid,
    pub endpoint_id: Uuid,
    pub endpoint_url: String,
    pub event_id: Uuid,
    pub event_type: String,
    pub email_id: Option<Uuid>,
    pub status: String,
    pub attempts: i32,
    pub last_status: Option<i32>,
    pub last_error: Option<String>,
    pub next_attempt_at: OffsetDateTime,
    pub delivered_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MailEvent {
    pub id: Uuid,
    pub account_id: Uuid,
    /// `None` for account-level events (`account.paused`).
    pub email_id: Option<Uuid>,
    #[sqlx(rename = "type")]
    pub event_type: String,
    pub payload: Json<serde_json::Value>,
    pub created_at: OffsetDateTime,
}
