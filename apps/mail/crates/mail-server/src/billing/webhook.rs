//! `POST /billing/webhooks/dodo`: Standard Webhooks signature check, replay
//! protection on `webhook-id`, then subscription/payment events → account
//! plan state.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use base64::Engine;
use hmac::{Hmac, Mac};
use mail_core::account::Actor;
use mail_core::store::{AuditRecord, BillingUpdate};
use mail_core::{CoreError, PgStore};
use serde_json::{json, Value};
use sha2::Sha256;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// Accepted clock skew for `webhook-timestamp`.
const TOLERANCE_SECS: i64 = 300;

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Verify `webhook-id`/`webhook-timestamp`/`webhook-signature` (Standard
/// Webhooks: HMAC-SHA256 over `{id}.{ts}.{body}` with the `whsec_` secret).
pub fn verify_standard_webhook(
    secret: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<String, &'static str> {
    let id = header(headers, "webhook-id").ok_or("missing webhook-id")?;
    let ts = header(headers, "webhook-timestamp").ok_or("missing webhook-timestamp")?;
    let sig_header = header(headers, "webhook-signature").ok_or("missing webhook-signature")?;
    let ts_num: i64 = ts.parse().map_err(|_| "bad webhook-timestamp")?;
    let now = OffsetDateTime::now_utc().unix_timestamp();
    if (now - ts_num).abs() > TOLERANCE_SECS {
        return Err("webhook-timestamp outside tolerance");
    }
    let raw = secret.strip_prefix("whsec_").unwrap_or(secret);
    let key = base64::engine::general_purpose::STANDARD
        .decode(raw)
        .map_err(|_| "webhook secret is not base64")?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|_| "bad webhook secret")?;
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(ts.as_bytes());
    mac.update(b".");
    mac.update(body);
    let expected = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    let ok = sig_header.split_whitespace().any(|entry| {
        entry
            .strip_prefix("v1,")
            .is_some_and(|sig| constant_time_eq(sig.as_bytes(), expected.as_bytes()))
    });
    if ok {
        Ok(id.to_string())
    } else {
        Err("signature mismatch")
    }
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for p in path {
        cur = cur.get(p)?;
    }
    cur.as_str()
}

fn time_at(v: &Value, path: &[&str]) -> Option<OffsetDateTime> {
    str_at(v, path).and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
}

/// Which account an event is about: our checkout metadata first, then the
/// stored Dodo ids.
async fn resolve_account(store: &PgStore, data: &Value) -> Result<Option<Uuid>, ApiError> {
    if let Some(id) = str_at(data, &["metadata", "account_id"]).and_then(|s| s.parse::<Uuid>().ok())
    {
        // Checkout metadata is caller-supplied: only trust an id that exists,
        // otherwise a stray event would fail on the customer FK (500 → Dodo
        // retries forever) instead of being ignored.
        return match store.account_by_id(id).await {
            Ok(_) => Ok(Some(id)),
            Err(CoreError::NotFound { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        };
    }
    let sub = str_at(data, &["subscription_id"]);
    let cust = str_at(data, &["customer", "customer_id"]);
    Ok(store.account_for_dodo_ids(sub, cust).await?)
}

/// Plan for a subscription event: the product's plan, else checkout metadata.
async fn resolve_plan(store: &PgStore, data: &Value) -> Result<Option<String>, ApiError> {
    if let Some(product) = str_at(data, &["product_id"]) {
        if let Some(plan) = store.plan_by_product(product).await? {
            return Ok(Some(plan.code));
        }
    }
    Ok(str_at(data, &["metadata", "plan"]).map(str::to_string))
}

async fn set_plan(
    store: &PgStore,
    account_id: Uuid,
    plan: &str,
    event: &str,
) -> Result<(), ApiError> {
    let before = store.account_by_id(account_id).await?;
    if before.plan != plan {
        store.set_account_plan(account_id, plan).await?;
        store
            .audit(AuditRecord {
                account_id,
                actor: &Actor {
                    kind: "system",
                    id: "dodo".into(),
                    label: Some("Dodo Payments webhook".into()),
                },
                action: "account.plan_changed",
                target_type: "account",
                target_id: Some(account_id.to_string()),
                detail: json!({ "from": before.plan, "to": plan, "event": event }),
            })
            .await?;
        tracing::info!(account = %account_id, from = %before.plan, to = plan, event, "plan changed by billing");
    }
    Ok(())
}

/// Apply one verified, unclaimed event.
async fn apply(store: &PgStore, event_type: &str, data: &Value) -> Result<Option<Uuid>, ApiError> {
    let Some(account_id) = resolve_account(store, data).await? else {
        tracing::warn!(event_type, "billing event for an unknown account; ignored");
        return Ok(None);
    };
    let cust = str_at(data, &["customer", "customer_id"]);
    let sub = str_at(data, &["subscription_id"]);
    let period_end = time_at(data, &["next_billing_date"]);
    let base = BillingUpdate {
        dodo_customer_id: cust,
        dodo_subscription_id: sub,
        event_type: Some(event_type),
        current_period_end: period_end,
        ..BillingUpdate::default()
    };
    match event_type {
        "subscription.active"
        | "subscription.renewed"
        | "subscription.plan_changed"
        | "subscription.unpaused" => {
            let plan = resolve_plan(store, data).await?;
            store
                .upsert_billing_customer(
                    account_id,
                    BillingUpdate {
                        status: Some("active"),
                        plan: plan.as_deref(),
                        clear_downgrade: true,
                        ..base
                    },
                )
                .await?;
            if let Some(plan) = plan {
                set_plan(store, account_id, &plan, event_type).await?;
            }
        }
        "subscription.updated" => {
            // Field sync only: status mirrors Dodo, plan follows `product_id`
            // when the subscription is active.
            let status = str_at(data, &["status"])
                .unwrap_or("active")
                .to_ascii_lowercase();
            let plan = resolve_plan(store, data).await?;
            store
                .upsert_billing_customer(
                    account_id,
                    BillingUpdate {
                        status: Some(&status),
                        plan: plan.as_deref(),
                        ..base
                    },
                )
                .await?;
            if status == "active" {
                if let Some(plan) = plan {
                    set_plan(store, account_id, &plan, event_type).await?;
                }
            }
        }
        "subscription.cancelled" => {
            let at_period_end = data
                .get("cancel_at_next_billing_date")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if at_period_end && period_end.is_some() {
                store
                    .upsert_billing_customer(
                        account_id,
                        BillingUpdate {
                            status: Some("cancelling"),
                            downgrade_at: period_end,
                            ..base
                        },
                    )
                    .await?;
            } else {
                store
                    .upsert_billing_customer(
                        account_id,
                        BillingUpdate {
                            status: Some("cancelled"),
                            plan: Some("free"),
                            clear_downgrade: true,
                            ..base
                        },
                    )
                    .await?;
                set_plan(store, account_id, "free", event_type).await?;
            }
        }
        "subscription.expired" | "subscription.failed" => {
            let status = event_type.trim_start_matches("subscription.");
            store
                .upsert_billing_customer(
                    account_id,
                    BillingUpdate {
                        status: Some(status),
                        plan: Some("free"),
                        clear_downgrade: true,
                        ..base
                    },
                )
                .await?;
            set_plan(store, account_id, "free", event_type).await?;
        }
        "subscription.on_hold" | "subscription.past_due" | "subscription.paused" => {
            // Payment trouble: keep the plan during Dodo's recovery window;
            // `expired`/`failed` is what finally downgrades.
            let status = event_type.trim_start_matches("subscription.");
            store
                .upsert_billing_customer(
                    account_id,
                    BillingUpdate {
                        status: Some(status),
                        ..base
                    },
                )
                .await?;
            store
                .insert_alert(
                    Some(account_id),
                    "billing.payment_trouble",
                    "warning",
                    &json!({ "event": event_type, "subscription_id": sub }),
                )
                .await?;
        }
        "payment.succeeded" if str_at(data, &["metadata", "kind"]) == Some("mail_credits") => {
            let Some(request_id) = str_at(data, &["metadata", "request_id"]) else {
                tracing::warn!(account = %account_id, "mail_credits payment webhook carries no request_id; nothing credited");
                return Ok(Some(account_id));
            };
            let payment_id = str_at(data, &["payment_id"]).or_else(|| str_at(data, &["id"]));
            let credited = store
                .credit_topup_paid(account_id, request_id, payment_id)
                .await?;
            tracing::info!(account = %account_id, request_id, credited, "mail credits webhook processed");
        }
        "payment.succeeded" | "payment.failed" | "payment.processing" | "payment.cancelled" => {
            store.upsert_billing_customer(account_id, base).await?;
        }
        _ => {
            tracing::debug!(event_type, "billing event type not handled");
        }
    }
    Ok(Some(account_id))
}

/// The webhook endpoint.
pub async fn receive(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let secret = state
        .dodo
        .as_ref()
        .and_then(|d| d.cfg.webhook_secret.clone())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "billing_not_configured",
                "DODO_WEBHOOK_SECRET is not set on this server.",
            )
        })?;
    let webhook_id = verify_standard_webhook(&secret, &headers, &body).map_err(|why| {
        tracing::warn!(why, "Dodo webhook rejected");
        ApiError::unauthorized(format!("Webhook signature rejected: {why}."))
    })?;
    let event: Value = serde_json::from_slice(&body)
        .map_err(|e| ApiError::bad_request(format!("Invalid JSON body: {e}")))?;
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let data = event.get("data").cloned().unwrap_or(Value::Null);

    if !state
        .store
        .claim_billing_event(&webhook_id, &event_type, None, &event)
        .await?
    {
        return Ok((
            StatusCode::OK,
            Json(json!({ "received": true, "duplicate": true })),
        ));
    }
    match apply(&state.store, &event_type, &data).await {
        Ok(account) => Ok((
            StatusCode::OK,
            Json(json!({ "received": true, "type": event_type, "account_id": account })),
        )),
        Err(e) => {
            // Undo the claim so Dodo's retry gets a second chance.
            let _ = state.store.release_billing_event(&webhook_id).await;
            Err(e)
        }
    }
}
