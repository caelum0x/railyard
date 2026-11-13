//! The event log: every status change is recorded, fanned out to the owning
//! account's subscribed webhooks, and (for bounces/complaints) reflected on
//! the suppression lists. Everything here is pool-based so the inbound server
//! can call it too.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::Result;
use crate::model::{Email, EmailStatus};
use crate::store::PgStore;
use crate::timefmt::rfc3339;

/// Build the Resend-shaped `data` object for an email. Test-mode sends carry
/// `"test": true`.
pub fn email_payload(email: &Email) -> Value {
    let mut data = json!({
        "created_at": rfc3339(email.created_at),
        "email_id": email.id,
        "message_id": email.message_id,
        "from": email.from_address,
        "to": email.to_addresses,
        "cc": email.cc,
        "bcc": email.bcc,
        "subject": email.subject,
        "tags": email.tags_object(),
    });
    if email.test {
        if let Some(obj) = data.as_object_mut() {
            obj.insert("test".into(), Value::Bool(true));
        }
    }
    data
}

/// Record `event_type` for `email` with optional extra fields merged into
/// `data`, and enqueue a delivery for every subscribed endpoint of the
/// email's account.
pub async fn emit(store: &PgStore, email: &Email, event_type: &str, extra: Value) -> Result<()> {
    let mut data = email_payload(email);
    if let (Some(base), Some(more)) = (data.as_object_mut(), extra.as_object()) {
        for (k, v) in more {
            base.insert(k.clone(), v.clone());
        }
    }
    let event = store
        .insert_event(email.account_id, email.id, event_type, &data)
        .await?;
    let mut payload = json!({
        "type": event_type,
        "created_at": rfc3339(event.created_at),
        "data": data,
    });
    if email.test {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("test".into(), Value::Bool(true));
        }
    }
    for endpoint in store
        .webhooks_for_event(email.account_id, event_type)
        .await?
    {
        store
            .enqueue_webhook_delivery(&endpoint, event.id, &payload)
            .await?;
    }
    Ok(())
}

/// Async feedback kinds the inbound server (or a feedback processor) reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundEventKind {
    Bounce,
    Complaint,
    Delivered,
    /// Soft bounce / delay notice (DSN `Action: delayed`, 4.x.x): the remote
    /// side keeps retrying, so nothing is suppressed.
    Delayed,
}

impl InboundEventKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bounce" | "bounced" => Some(Self::Bounce),
            "complaint" | "complained" => Some(Self::Complaint),
            "delivered" | "delivery" => Some(Self::Delivered),
            "delayed" | "delivery_delayed" | "soft_bounce" => Some(Self::Delayed),
            _ => None,
        }
    }
}

/// Detail accompanying an inbound event.
#[derive(Debug, Clone, Default)]
pub struct InboundDetail {
    /// The recipient concerned; `None` applies to every recipient.
    pub recipient: Option<String>,
    /// SMTP / DSN code when known, e.g. 550.
    pub code: Option<u16>,
    pub message: String,
}

/// Apply an asynchronous delivery report to an email: update its status,
/// suppress the recipient on bounce/complaint (account list, plus the global
/// list for these reasons), and fire the webhook event.
pub async fn record_inbound_event(
    pool: &PgPool,
    email_id: Uuid,
    kind: InboundEventKind,
    detail: InboundDetail,
) -> Result<()> {
    let store = PgStore::new(pool.clone());
    let email = store.email_by_id(email_id).await?;
    let targets: Vec<String> = match &detail.recipient {
        Some(r) => vec![r.clone()],
        None => email
            .to_addresses
            .iter()
            .chain(&email.cc)
            .chain(&email.bcc)
            .cloned()
            .collect(),
    };
    let (status, event_type, reason) = match kind {
        InboundEventKind::Bounce => (EmailStatus::Bounced, "email.bounced", Some("hard_bounce")),
        InboundEventKind::Complaint => (
            EmailStatus::Complained,
            "email.complained",
            Some("complaint"),
        ),
        InboundEventKind::Delivered => (EmailStatus::Delivered, "email.delivered", None),
        InboundEventKind::Delayed => (EmailStatus::DeliveryDelayed, "email.delivery_delayed", None),
    };
    // Test-mode sends never touch the suppression lists.
    if let (Some(reason), false) = (reason, email.test) {
        for address in &targets {
            store
                .suppress(
                    email.account_id,
                    address,
                    reason,
                    Some(email_id),
                    Some(&detail.message),
                )
                .await?;
        }
    }
    store.set_email_status(email_id, status).await?;
    let extra = match kind {
        InboundEventKind::Bounce => json!({
            "bounce": { "type": "Permanent", "subType": "General", "message": detail.message, "code": detail.code, "recipients": targets }
        }),
        InboundEventKind::Complaint => {
            json!({ "complaint": { "message": detail.message, "recipients": targets } })
        }
        InboundEventKind::Delivered => {
            json!({ "delivery": { "message": detail.message, "recipients": targets } })
        }
        InboundEventKind::Delayed => {
            json!({ "delayed": { "message": detail.message, "code": detail.code, "recipients": targets } })
        }
    };
    emit(&store, &email, event_type, extra).await?;
    if reason.is_some() && !email.test {
        let trigger = if kind == InboundEventKind::Bounce {
            "bounce"
        } else {
            "complaint"
        };
        if let Err(e) = crate::reputation::review_account(&store, email.account_id, trigger).await {
            tracing::warn!(account = %email.account_id, error = %e, "reputation review failed");
        }
    }
    Ok(())
}

/// Record an open or click (tracking endpoints).
pub async fn record_engagement(
    store: &PgStore,
    email_id: Uuid,
    clicked_url: Option<&str>,
) -> Result<()> {
    let email = store.email_by_id(email_id).await?;
    let current = email.status();
    if !matches!(
        current,
        EmailStatus::Sent | EmailStatus::Delivered | EmailStatus::Opened | EmailStatus::Clicked
    ) {
        return Ok(());
    }
    let (status, event_type, extra) = match clicked_url {
        Some(url) => (
            EmailStatus::Clicked,
            "email.clicked",
            json!({ "click": { "link": url } }),
        ),
        None => (EmailStatus::Opened, "email.opened", json!({})),
    };
    if current != EmailStatus::Clicked {
        store.set_email_status(email_id, status).await?;
    }
    emit(store, &email, event_type, extra).await
}
