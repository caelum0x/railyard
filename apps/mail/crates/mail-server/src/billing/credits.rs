//! SCR-1: buying send credits for the pay-as-you-go plan — `GET
//! /billing/credits` (balance + price), `POST /billing/credits/checkout`
//! (Dodo hosted checkout for a top-up) and `POST /billing/credits/confirm`
//! (asks Dodo directly for the session's status on the return-URL redirect;
//! the signed `checkout.completed`/`payment.succeeded` webhook,
//! `webhook::receive`, is the other, authoritative path — whichever lands
//! first credits the balance, the other is then a no-op by `request_id`).
//!
//! A top-up buys a $1 (configurable) one-time Dodo product
//! (`DODO_PRODUCT_MAIL_CREDITS_UNIT`) `amount_cents / 100` times — the same
//! "unit product bought N times" shape Scribase's own Creem top-up uses —
//! so no second product has to be created per price point.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mail_core::plan::EffectiveLimits;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::billing_unavailable;
use crate::auth::{Auth, Capability};
use crate::env::{opt as env_opt, parse as env_parse};
use crate::error::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/billing/credits", get(balance))
        .route("/billing/credits/checkout", post(checkout))
        .route("/billing/credits/confirm", post(confirm))
}

/// `$1 = 100` cents is the unit product's price; must match the product's
/// real price in the Dodo dashboard.
fn unit_cents() -> anyhow::Result<i32> {
    env_parse("MAIL_CREDITS_UNIT_CENTS", 100)
}

/// `(minimum, maximum)` a single top-up may buy, in cents.
fn amount_bounds() -> anyhow::Result<(i32, i32)> {
    Ok((
        env_parse("MAIL_CREDITS_MIN_CENTS", 100)?,
        env_parse("MAIL_CREDITS_MAX_CENTS", 50_000)?,
    ))
}

fn product_id() -> Option<String> {
    env_opt("DODO_PRODUCT_MAIL_CREDITS_UNIT")
}

/// Millicents of balance a top-up of `amount_cents` grants: 1:1 with the
/// dollar amount paid (balance is spent at the plan's real per-email rate).
fn credit_millicents_for(amount_cents: i32) -> i64 {
    i64::from(amount_cents) * 1000
}

fn price_display(limits: &EffectiveLimits) -> Value {
    json!({
        "overage_cents_per_1000": limits.overage_cents_per_1000,
        "price_per_email_millicents": limits.overage_cents_per_1000,
        "label": format!(
            "${}.{:02} per 1,000 emails",
            limits.overage_cents_per_1000 / 100,
            limits.overage_cents_per_1000 % 100
        ),
    })
}

/// `GET /billing/credits`: balance + price, for the dashboard's "Send
/// credits" card. `configured: false` on a plan that does not use prepaid
/// credits, or when no credits product is bound yet.
async fn balance(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let plan = state.store.plan_for_account(&auth.account).await?;
    let limits = plan.effective(&auth.account.limits());
    let (min, max) = amount_bounds().map_err(|e| ApiError::internal(e.to_string()))?;
    let balance_millicents = if limits.requires_prepaid_balance {
        state
            .store
            .credit_balance_millicents(auth.account_id())
            .await?
    } else {
        0
    };
    Ok(Json(json!({
        "object": "mail_credits",
        "plan": plan.code,
        "requires_prepaid_balance": limits.requires_prepaid_balance,
        "balance_millicents": balance_millicents,
        "price": price_display(&limits),
        "top_up": {
            "configured": state.dodo.is_some() && product_id().is_some(),
            "unit_cents": unit_cents().map_err(|e| ApiError::internal(e.to_string()))?,
            "min_cents": min,
            "max_cents": max,
        },
    })))
}

#[derive(Debug, Deserialize)]
struct CheckoutBody {
    amount_cents: i32,
    /// Overrides the configured return URL (the dashboard sends its own).
    success_url: Option<String>,
}

fn own_return_url<'a>(candidate: Option<&'a str>, public_base_url: &str) -> Option<&'a str> {
    let base = public_base_url.trim_end_matches('/');
    candidate.map(str::trim).filter(|u| {
        *u == base || u.starts_with(&format!("{base}/")) || u.starts_with(&format!("{base}#"))
    })
}

async fn payer(state: &AppState, auth: &Auth) -> Result<(String, String), ApiError> {
    use crate::auth::Principal;
    if let Principal::User { email, .. } = &auth.principal {
        return Ok((email.clone(), auth.account.name.clone()));
    }
    let members = state.store.list_members(auth.account_id()).await?;
    members
        .iter()
        .find(|m| m.role == "owner")
        .or(members.first())
        .map(|m| (m.email.clone(), auth.account.name.clone()))
        .ok_or_else(|| ApiError::validation("The account has no members to bill."))
}

/// `POST /billing/credits/checkout` — `{"amount_cents": 500}` buys $5 of
/// send credits (= 50,000 emails at $0.10/1,000). Owner or admin.
async fn checkout(
    State(state): State<AppState>,
    auth: Auth,
    body: Json<CheckoutBody>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let dodo = state.dodo.clone().ok_or_else(billing_unavailable)?;
    let product = product_id().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "billing_not_configured",
            "DODO_PRODUCT_MAIL_CREDITS_UNIT is not configured on this server.",
        )
    })?;
    let unit = unit_cents().map_err(|e| ApiError::internal(e.to_string()))?;
    let (min, max) = amount_bounds().map_err(|e| ApiError::internal(e.to_string()))?;
    let amount = body.0.amount_cents;
    if amount < min || amount > max || amount % unit != 0 {
        return Err(ApiError::validation(format!(
            "amount_cents must be between {min} and {max} in steps of {unit} (for example {} for ${}).",
            unit * 5,
            unit * 5 / 100
        )));
    }
    let (email, name) = payer(&state, &auth).await?;
    let request_id = format!("mcr_{}", Uuid::new_v4().simple());
    let return_url = own_return_url(body.0.success_url.as_deref(), &state.cfg.public_base_url);
    let metadata = json!({
        "kind": "mail_credits",
        "account_id": auth.account_id(),
        "request_id": request_id,
    });
    let session = dodo
        .create_checkout(
            &product,
            i64::from(amount / unit),
            &email,
            &name,
            metadata,
            return_url,
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Dodo mail-credits checkout failed");
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "billing_provider_error",
                "Checkout could not be created. Try again.",
            )
        })?;
    let url = session.checkout_url.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "billing_provider_error",
            "Checkout returned no URL.",
        )
    })?;
    state
        .store
        .create_credit_topup(
            auth.account_id(),
            &request_id,
            amount,
            credit_millicents_for(amount),
            &session.session_id,
        )
        .await?;
    Ok(Json(json!({
        "object": "mail_credits_checkout",
        "request_id": request_id,
        "session_id": session.session_id,
        "checkout_url": url,
        "amount_cents": amount,
        "environment": dodo.cfg.environment,
    })))
}

#[derive(Debug, Deserialize)]
struct ConfirmBody {
    request_id: String,
}

/// `POST /billing/credits/confirm` — `{"request_id": "mcr_..."}` from the
/// return-URL page. Asks Dodo directly for the session's `payment_status`;
/// credits once that is a success. Idempotent (same `request_id` as the
/// webhook, so whichever path runs first wins and the other is a no-op).
async fn confirm(
    State(state): State<AppState>,
    auth: Auth,
    body: Json<ConfirmBody>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let topup = state
        .store
        .credit_topup_by_request(auth.account_id(), &body.0.request_id)
        .await?
        .ok_or_else(|| ApiError::validation("Unknown request_id for this account."))?;
    let mut credited = topup.status == "paid";
    if !credited {
        let dodo = state.dodo.clone().ok_or_else(billing_unavailable)?;
        let session_id = topup
            .checkout_session_id
            .as_deref()
            .ok_or_else(|| ApiError::internal("mail credits top-up has no checkout session id"))?;
        let session = dodo.retrieve_checkout(session_id).await.map_err(|e| {
            tracing::error!(error = %e, "Dodo checkout retrieve failed");
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "billing_provider_error",
                "Could not check the checkout status. Try again.",
            )
        })?;
        let status = session
            .get("payment_status")
            .and_then(Value::as_str)
            .or_else(|| session.get("status").and_then(Value::as_str))
            .unwrap_or("");
        let payment_id = session.get("payment_id").and_then(Value::as_str);
        if matches!(status, "succeeded" | "completed" | "success") {
            credited = state
                .store
                .credit_topup_paid(auth.account_id(), &body.0.request_id, payment_id)
                .await?;
            if credited {
                tracing::info!(account = %auth.account_id(), request_id = %body.0.request_id, "mail credits top-up confirmed via checkout retrieve");
            }
        }
    }
    let balance = state
        .store
        .credit_balance_millicents(auth.account_id())
        .await?;
    Ok(Json(json!({
        "object": "mail_credits_confirm",
        "request_id": body.0.request_id,
        "credited": credited,
        "balance_millicents": balance,
    })))
}
