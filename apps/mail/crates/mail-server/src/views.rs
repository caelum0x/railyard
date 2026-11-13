//! Resend-shaped JSON renderings of the domain records.

use mail_core::account::{Account, AccountInvite, AccountMember, AccountWithRole, AuditEntry};
use mail_core::model::{
    ApiKey, Domain, Email, MailEvent, Suppression, WebhookDeliveryLog, WebhookEndpoint,
};
use mail_core::timefmt::resend_ts;
use serde_json::{json, Value};

/// Payload keys that hold the per-kind detail object an event was emitted
/// with (`{"bounce": {code, message, recipients}}`, `{"failed": {reason}}`…).
const EVENT_DETAIL_KEYS: [&str; 7] = [
    "bounce",
    "complaint",
    "failed",
    "suppressed",
    "delayed",
    "click",
    "open",
];

/// One line of human detail for an event: `550 5.1.1 … (bob@x)`, the relay
/// error, the suppression reason, or just the recipients it concerned.
fn event_message(payload: &Value) -> Option<String> {
    let detail = EVENT_DETAIL_KEYS
        .iter()
        .find_map(|k| payload.get(k).filter(|v| v.is_object()))
        .unwrap_or(payload);
    let text = |k: &str| {
        detail
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let code = detail.get("code").and_then(Value::as_u64);
    let reason = text("message")
        .or_else(|| text("reason"))
        .or_else(|| text("error"))
        .or_else(|| text("link"));
    let recipients: Vec<&str> = detail
        .get("recipients")
        .or_else(|| payload.get("recipients"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let who = (!recipients.is_empty()).then(|| recipients.join(", "));
    // A reply line like "550 5.1.1 …" already starts with its code.
    let reason = reason.map(|r| match code {
        Some(c) if !r.starts_with(&c.to_string()) => format!("{c} {r}"),
        _ => r.to_string(),
    });
    match (reason, who) {
        (Some(r), Some(w)) if !r.contains(&w) => Some(format!("{r} ({w})")),
        (Some(r), _) => Some(r),
        (None, Some(w)) => Some(w),
        (None, None) => code.map(|c| c.to_string()),
    }
}

/// One row of `GET /emails/{id}/events`: the event type, a one-line human
/// detail pulled from the recorded payload, and when it happened.
pub fn email_event(ev: &MailEvent) -> Value {
    let message = event_message(&ev.payload.0);
    json!({
        "object": "email_event",
        "id": ev.id,
        "email_id": ev.email_id,
        "type": ev.event_type,
        "message": message,
        "created_at": resend_ts(ev.created_at),
    })
}

/// One row of the webhook delivery log.
pub fn webhook_delivery(d: &WebhookDeliveryLog) -> Value {
    json!({
        "object": "webhook_delivery",
        "id": d.id,
        "webhook_id": d.endpoint_id,
        "endpoint": d.endpoint_url,
        "event_id": d.event_id,
        "type": d.event_type,
        "email_id": d.email_id,
        "status": d.status,
        "response_status": d.last_status,
        "error": d.last_error,
        "attempts": d.attempts,
        "next_attempt_at": (d.status == "pending").then(|| resend_ts(d.next_attempt_at)),
        "delivered_at": d.delivered_at.map(resend_ts),
        "created_at": resend_ts(d.created_at),
    })
}

/// `GET /emails/{id}` body.
pub fn email_full(e: &Email) -> Value {
    json!({
        "object": "email",
        "id": e.id,
        "message_id": e.message_id,
        "to": e.to_addresses,
        "from": e.from_address,
        "created_at": resend_ts(e.created_at),
        "subject": e.subject,
        "html": e.html,
        "text": e.text,
        "bcc": e.bcc,
        "cc": e.cc,
        "reply_to": e.reply_to,
        "last_event": e.status,
        "scheduled_at": e.scheduled_at.map(resend_ts),
        "tags": e.tags.0,
        "test": e.test,
    })
}

/// One entry of `GET /emails`.
pub fn email_summary(e: &Email) -> Value {
    json!({
        "id": e.id,
        "message_id": e.message_id,
        "to": e.to_addresses,
        "from": e.from_address,
        "created_at": resend_ts(e.created_at),
        "subject": e.subject,
        "bcc": e.bcc,
        "cc": e.cc,
        "reply_to": e.reply_to,
        "last_event": e.status,
        "scheduled_at": e.scheduled_at.map(resend_ts),
        "test": e.test,
    })
}

/// `{ "object": <kind>, "id": ... }`
pub fn object_ref(kind: &str, id: impl ToString) -> Value {
    json!({ "object": kind, "id": id.to_string() })
}

/// `{ "object": <kind>, "id": ..., "deleted": true }`
pub fn deleted(kind: &str, id: impl ToString) -> Value {
    json!({ "object": kind, "id": id.to_string(), "deleted": true })
}

/// `{ "object": "list", "has_more": ..., "data": [...] }`
pub fn list(data: Vec<Value>, has_more: bool) -> Value {
    json!({ "object": "list", "has_more": has_more, "data": data })
}

fn capabilities() -> Value {
    json!({ "sending": "enabled", "receiving": "disabled" })
}

/// Full domain (create / get).
pub fn domain_full(d: &Domain) -> Value {
    json!({
        "object": "domain",
        "id": d.id,
        "name": d.name,
        "status": d.status,
        "created_at": resend_ts(d.created_at),
        "region": d.region,
        "return_path": d.return_path,
        "open_tracking": d.open_tracking,
        "click_tracking": d.click_tracking,
        "dkim_selector": d.dkim_selector,
        "capabilities": capabilities(),
        "records": d.records.0,
    })
}

/// One entry of `GET /domains`.
pub fn domain_summary(d: &Domain) -> Value {
    json!({
        "id": d.id,
        "name": d.name,
        "status": d.status,
        "created_at": resend_ts(d.created_at),
        "region": d.region,
        "open_tracking": d.open_tracking,
        "click_tracking": d.click_tracking,
        "capabilities": capabilities(),
    })
}

/// One entry of `GET /api-keys`.
pub fn api_key_summary(k: &ApiKey) -> Value {
    json!({
        "id": k.id,
        "name": k.name,
        "permission": k.permission,
        "domain_id": k.domain_id,
        "key_prefix": k.key_prefix,
        "mode": if k.is_test { "test" } else { "live" },
        "created_at": resend_ts(k.created_at),
        "last_used_at": k.last_used_at.map(resend_ts),
    })
}

/// Webhook endpoint (get / list entry). The secret is only in `with_secret`.
pub fn webhook_summary(w: &WebhookEndpoint) -> Value {
    json!({
        "object": "webhook",
        "id": w.id,
        "created_at": resend_ts(w.created_at),
        "status": w.status,
        "endpoint": w.url,
        "events": w.events,
    })
}

pub fn webhook_with_secret(w: &WebhookEndpoint) -> Value {
    let mut v = webhook_summary(w);
    if let Some(obj) = v.as_object_mut() {
        obj.insert("signing_secret".into(), Value::String(w.secret.clone()));
    }
    v
}

pub fn suppression(s: &Suppression) -> Value {
    json!({
        "object": "suppression",
        "email": s.address,
        "reason": s.reason,
        "source_email_id": s.source_email_id,
        "detail": s.detail,
        "created_at": resend_ts(s.created_at),
    })
}

pub fn account(a: &Account) -> Value {
    json!({
        "object": "account",
        "id": a.id,
        "name": a.name,
        "plan": a.plan,
        "status": a.status,
        "tier": a.tier,
        "paused_reason": a.paused_reason,
        "limits": a.limits.0,
        "created_at": resend_ts(a.created_at),
    })
}

/// Account plus the caller's role (`GET /accounts`).
pub fn account_with_role(a: &AccountWithRole) -> Value {
    json!({
        "object": "account",
        "id": a.id,
        "name": a.name,
        "plan": a.plan,
        "status": a.status,
        "tier": a.tier,
        "limits": a.limits.0,
        "created_at": resend_ts(a.created_at),
        "role": a.role,
    })
}

pub fn member(m: &AccountMember) -> Value {
    json!({
        "object": "member",
        "user_id": m.user_id,
        "email": m.email,
        "role": m.role,
        "created_at": resend_ts(m.created_at),
    })
}

pub fn invite(i: &AccountInvite) -> Value {
    json!({
        "object": "invite",
        "id": i.id,
        "email": i.email,
        "role": i.role,
        "invited_by": i.invited_by,
        "expires_at": resend_ts(i.expires_at),
        "created_at": resend_ts(i.created_at),
    })
}

pub fn audit_entry(e: &AuditEntry) -> Value {
    json!({
        "object": "audit_entry",
        "id": e.id,
        "actor": { "type": e.actor_type, "id": e.actor_id, "label": e.actor_label },
        "action": e.action,
        "target": { "type": e.target_type, "id": e.target_id },
        "detail": e.detail.0,
        "created_at": resend_ts(e.created_at),
    })
}
