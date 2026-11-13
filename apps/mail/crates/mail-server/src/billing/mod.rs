//! `/billing`: plan + period usage + limits (`GET`), Dodo hosted checkout
//! (`POST /billing/checkout`), customer portal (`POST /billing/portal`) and
//! the signed Dodo webhook (`POST /billing/webhooks/dodo`).

pub mod dodo;
pub mod meter;
pub mod webhook;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use mail_core::plan::{current_period, overage_cents, period_key};
use mail_core::Plan;
use serde::Deserialize;
use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::auth::{Auth, Capability, Principal};
use crate::error::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/billing", get(summary))
        .route("/billing/plans", get(plans))
        .route("/billing/checkout", post(checkout))
        .route("/billing/portal", post(portal))
        .route("/billing/webhooks/dodo", post(webhook::receive))
}

fn plan_view(p: &Plan) -> Value {
    json!({
        "code": p.code,
        "name": p.name,
        "price_cents": p.price_cents,
        "currency": p.currency,
        "emails_per_month": p.emails_per_month,
        "emails_per_day": p.emails_per_day,
        "emails_per_hour": p.emails_per_hour,
        "max_domains": p.max_domains,
        "max_webhooks": p.max_webhooks,
        "max_message_bytes": p.max_message_bytes,
        "overage_allowed": p.overage_allowed,
        "overage_cents_per_1000": p.overage_cents_per_1000,
        "purchasable": p.is_purchasable(),
    })
}

fn billing_unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "billing_not_configured",
        "Billing is not configured on this server (DODO_API_KEY). Contact support to change plans.",
    )
}

/// Public price list.
async fn plans(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let plans = state.store.list_plans(true).await?;
    Ok(Json(
        json!({ "object": "list", "data": plans.iter().map(plan_view).collect::<Vec<_>>() }),
    ))
}

/// Plan, usage this period, effective limits, next reset, subscription state.
async fn summary(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Read)?;
    let account = &auth.account;
    let plan = state.store.plan_for_account(account).await?;
    let limits = plan.effective(&account.limits());
    let now = OffsetDateTime::now_utc();
    let (period_start, next_reset) = current_period(now);
    let (today, month) = state.store.usage_today_and_month(account.id).await?;
    let included = limits.emails_per_month;
    let overage = included.map_or(0, |inc| (month - inc).max(0));
    let remaining = included.map(|inc| (inc - month).max(0));
    let (queued, reported) = state
        .store
        .usage_report_totals(account.id, &period_key(now))
        .await?;
    let customer = state.store.billing_customer(account.id).await?;
    Ok(Json(json!({
        "object": "billing",
        "account_id": account.id,
        "plan": plan_view(&plan),
        "limits": limits,
        "tier": account.tier,
        "status": account.status,
        "period": {
            "start": mail_core::timefmt::rfc3339(period_start),
            "next_reset": mail_core::timefmt::rfc3339(next_reset),
        },
        "usage": {
            "emails_this_month": month,
            "emails_today": today,
            "included": included,
            "remaining": remaining,
            "overage_emails": overage,
            "overage_cost_cents": if limits.overage_allowed { overage_cents(overage, limits.overage_cents_per_1000) } else { 0 },
            "overage_reported_to_billing": reported,
            "overage_queued_for_billing": queued,
        },
        "subscription": customer.as_ref().map(|c| json!({
            "status": c.status,
            "plan": c.plan,
            "customer_id": c.dodo_customer_id,
            "subscription_id": c.dodo_subscription_id,
            "current_period_end": c.current_period_end.map(mail_core::timefmt::rfc3339),
            "downgrade_at": c.downgrade_at.map(mail_core::timefmt::rfc3339),
        })),
        "checkout_available": state.dodo.is_some(),
        "portal_available": state.dodo.is_some() && customer.as_ref().is_some_and(|c| c.dodo_customer_id.is_some()),
        "upgrade_url": state.cfg.upgrade_url,
        "provider": state.dodo.as_ref().map(|d| json!({ "name": "dodopayments", "environment": d.cfg.environment })),
    })))
}

#[derive(Debug, Deserialize)]
struct CheckoutBody {
    plan: Option<String>,
}

/// Email + name of the human paying: the signed-in user, or the account's
/// first owner for API-key callers.
async fn payer(state: &AppState, auth: &Auth) -> Result<(String, String), ApiError> {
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

/// Hosted Dodo checkout for a purchasable plan.
async fn checkout(
    State(state): State<AppState>,
    auth: Auth,
    body: Json<CheckoutBody>,
) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let dodo = state.dodo.clone().ok_or_else(billing_unavailable)?;
    let code = body
        .0
        .plan
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::missing_field("`plan` is required (e.g. \"pro\")."))?
        .to_ascii_lowercase();
    let plan = state
        .store
        .plan_by_code(&code)
        .await?
        .filter(|p| p.public)
        .ok_or_else(|| ApiError::validation(format!("Unknown plan `{code}`.")))?;
    let product = plan
        .dodo_product_id
        .clone()
        .filter(|_| plan.is_purchasable())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "plan_not_purchasable",
                format!("The {} plan cannot be bought through checkout.", plan.name),
            )
        })?;
    if auth.account.plan == plan.code {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_on_plan",
            format!("This account is already on the {} plan.", plan.name),
        ));
    }
    let (email, name) = payer(&state, &auth).await?;
    let metadata =
        json!({ "account_id": auth.account_id(), "plan": plan.code, "source": "scribase-mail" });
    let session = dodo
        .create_checkout(&product, &email, &name, metadata)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Dodo checkout failed");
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
        .upsert_billing_customer(
            auth.account_id(),
            mail_core::store::BillingUpdate {
                status: Some("checkout_started"),
                plan: Some(&plan.code),
                event_type: Some("checkout.created"),
                ..Default::default()
            },
        )
        .await?;
    state
        .store
        .audit(mail_core::store::AuditRecord {
            account_id: auth.account_id(),
            actor: &auth.actor(),
            action: "billing.checkout_created",
            target_type: "plan",
            target_id: Some(plan.code.clone()),
            detail: json!({ "session_id": session.session_id, "email": email }),
        })
        .await?;
    Ok(Json(json!({
        "object": "checkout_session",
        "plan": plan.code,
        "session_id": session.session_id,
        "checkout_url": url,
        "environment": dodo.cfg.environment,
    })))
}

/// Dodo customer portal link (invoices, payment method, cancel).
async fn portal(State(state): State<AppState>, auth: Auth) -> Result<Json<Value>, ApiError> {
    auth.require(Capability::Manage)?;
    let dodo = state.dodo.clone().ok_or_else(billing_unavailable)?;
    let customer_id = state
        .store
        .billing_customer(auth.account_id())
        .await?
        .and_then(|c| c.dodo_customer_id)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "no_billing_customer",
                "This account has no billing customer yet. Start a checkout first.",
            )
        })?;
    let link = dodo.portal_link(&customer_id).await.map_err(|e| {
        tracing::error!(error = %e, "Dodo portal link failed");
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "billing_provider_error",
            "The billing portal is unavailable right now.",
        )
    })?;
    Ok(Json(
        json!({ "object": "portal_session", "link": link, "expires_in": 86400 }),
    ))
}
