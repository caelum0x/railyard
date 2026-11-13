//! Webhook signing (Svix-compatible scheme) and the delivery worker.
//!
//! Headers: `webhook-id`, `webhook-timestamp`, `webhook-signature: v1,<b64>`
//! where the signature is HMAC-SHA256 over `"{id}.{timestamp}.{body}"` keyed
//! by the base64-decoded part of the `whsec_...` secret. The same three values
//! are also sent as `svix-*` so Resend SDK verifiers accept them.

use std::net::IpAddr;
use std::time::Duration;

use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use time::OffsetDateTime;
use url::Url;

use crate::config::{webhook_backoff_secs, CoreConfig};
use crate::error::{CoreError, Result};
use crate::model::WebhookDelivery;
use crate::store::PgStore;

/// Event types an endpoint may subscribe to.
pub const EVENT_TYPES: &[&str] = &[
    "email.sent",
    "email.delivered",
    "email.delivery_delayed",
    "email.bounced",
    "email.complained",
    "email.failed",
    "email.opened",
    "email.clicked",
    "email.suppressed",
    "account.paused",
    "account.resumed",
];

/// Compute the `v1,` signature for one delivery.
pub fn sign(secret: &str, id: &str, timestamp: i64, body: &str) -> Result<String> {
    let raw = secret.strip_prefix("whsec_").unwrap_or(secret);
    let key = base64::engine::general_purpose::STANDARD
        .decode(raw)
        .map_err(|_| CoreError::Crypto("webhook secret is not base64".into()))?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&key).map_err(|e| CoreError::Crypto(e.to_string()))?;
    mac.update(format!("{id}.{timestamp}.{body}").as_bytes());
    let sig = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    Ok(format!("v1,{sig}"))
}

/// Validate a webhook endpoint URL (http(s), public host unless dev allows).
pub fn validate_endpoint_url(cfg: &CoreConfig, raw: &str) -> Result<String> {
    let url = Url::parse(raw.trim())
        .map_err(|_| CoreError::validation("`endpoint` must be a valid URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(CoreError::validation("`endpoint` must use http or https"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| CoreError::validation("`endpoint` must have a host"))?;
    if !cfg.allow_private_webhooks && is_private_host(host) {
        return Err(CoreError::validation("`endpoint` must be a public host"));
    }
    Ok(url.to_string())
}

fn is_private_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return true;
    }
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00
        }
        Err(_) => false,
    }
}

/// Validate the `events` array.
pub fn validate_events(events: &[String]) -> Result<Vec<String>> {
    if events.is_empty() {
        return Err(CoreError::validation(
            "`events` must contain at least one event type",
        ));
    }
    for e in events {
        if !EVENT_TYPES.contains(&e.as_str()) {
            return Err(CoreError::validation(format!("unknown event type `{e}`")));
        }
    }
    let mut out = events.to_vec();
    out.sort();
    out.dedup();
    Ok(out)
}

/// Run forever: claim due deliveries, POST them, record the outcome.
pub async fn run_delivery_worker(store: PgStore) {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "webhook worker: cannot build HTTP client");
            return;
        }
    };
    loop {
        match store.claim_due_webhook_deliveries(20).await {
            Ok(batch) if batch.is_empty() => tokio::time::sleep(Duration::from_secs(2)).await,
            Ok(batch) => {
                for d in batch {
                    deliver_one(&store, &client, d).await;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "webhook worker: claim failed");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

async fn deliver_one(store: &PgStore, client: &reqwest::Client, d: WebhookDelivery) {
    let endpoint = match store.webhook_by_id(d.endpoint_id).await {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(delivery = %d.id, error = %e, "webhook endpoint vanished");
            let _ = store
                .finish_webhook_delivery(d.id, "failed", None, Some("endpoint deleted"), None)
                .await;
            return;
        }
    };
    let body = d.payload.0.to_string();
    let id = format!("msg_{}", d.id.simple());
    let ts = OffsetDateTime::now_utc().unix_timestamp();
    let signature = match sign(&endpoint.secret, &id, ts, &body) {
        Ok(s) => s,
        Err(e) => {
            let _ = store
                .finish_webhook_delivery(d.id, "failed", None, Some(&e.to_string()), None)
                .await;
            return;
        }
    };
    let response = client
        .post(&endpoint.url)
        .header("content-type", "application/json")
        .header("webhook-id", &id)
        .header("webhook-timestamp", ts.to_string())
        .header("webhook-signature", &signature)
        .header("svix-id", &id)
        .header("svix-timestamp", ts.to_string())
        .header("svix-signature", &signature)
        .body(body)
        .send()
        .await;

    let (http_status, error) = match &response {
        Ok(r) if r.status().is_success() => (Some(r.status().as_u16() as i32), None),
        Ok(r) => (
            Some(r.status().as_u16() as i32),
            Some(format!("HTTP {}", r.status())),
        ),
        Err(e) => (None, Some(e.to_string())),
    };
    let (status, next) = next_state(d.attempts, error.is_none());
    tracing::info!(delivery = %d.id, url = %endpoint.url, status, http = ?http_status, "webhook delivery");
    if let Err(e) = store
        .finish_webhook_delivery(d.id, status, http_status, error.as_deref(), next)
        .await
    {
        tracing::warn!(delivery = %d.id, error = %e, "webhook worker: finish failed");
    }
}

/// Delivered, failed for good, or pending with a retry time.
fn next_state(attempts: i32, ok: bool) -> (&'static str, Option<OffsetDateTime>) {
    if ok {
        ("delivered", None)
    } else if attempts + 1 >= CoreConfig::MAX_WEBHOOK_ATTEMPTS {
        ("failed", None)
    } else {
        let next =
            OffsetDateTime::now_utc() + Duration::from_secs(webhook_backoff_secs(attempts) as u64);
        ("pending", Some(next))
    }
}
