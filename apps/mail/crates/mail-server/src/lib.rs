//! # mail-server
//!
//! The axum HTTP service for Scribase Mail: a multi-tenant, Resend-compatible
//! JSON API (`/emails`, `/domains`, `/api-keys`, `/webhooks`,
//! `/suppressions`), account management (`/accounts`, members, invitations,
//! `/usage`, `/audit-log`), the hosted unsubscribe and tracking endpoints,
//! `/healthz`, the mounted `mail-auth` login router and `mail-hooks` Supabase
//! hook router, the embedded SMTP submission listeners (`mail-submit`), the
//! inbound HTTPS ingest (`mail-inbound`), the OCI control plane (`mail-oci`:
//! domain onboarding + suppression mirror), the `RelayPool` transport
//! (`mail-mta`) and the background send and webhook workers. Independent
//! implementation, written without reference to useSend source.
//!
//! Credentials: `Authorization: Bearer sk_...` (API key, live or `sk_test_`)
//! or `Bearer <mail-auth session JWT>` + `X-Account-Id`.
//!
//! | Method + path | Purpose | Needs |
//! |---|---|---|
//! | `POST /emails`, `POST /emails/batch` | enqueue (`Idempotency-Key` honoured) | send |
//! | `GET /emails?test=`, `GET /emails/{id}`, `PATCH /emails/{id}`, `POST /emails/{id}/cancel` | list / get / reschedule / cancel | read / send |
//! | `GET /emails/{id}/events`, `GET /emails/{id}/webhook-deliveries` | status history with timestamps; webhook delivery log | read |
//! | `POST /emails/{id}/events` | report delivered/bounced/complained (feedback hook) | manage |
//! | `/domains...`, `POST /domains/{id}/verify` | domains + DKIM/SPF/DMARC records, real DNS verify | manage (read to list) |
//! | `/api-keys...` | keys, hashed, shown once; `"mode":"test"` for `sk_test_` | manage |
//! | `/webhooks...`, `GET /webhooks/{id}/deliveries` | signed webhook endpoints; delivery log | webhooks (read for the log) |
//! | `/suppressions?q=...` | per-account suppression list, substring search | manage (read to list) |
//! | `GET /billing`, `POST /billing/checkout` | plan + usage; hosted checkout | read / manage |
//! | `/dashboard/` | static customer dashboard (`DASHBOARD_DIR`) | none (JWT inside) |
//! | `POST /accounts`, `GET /accounts` | create (creator = owner), list mine | session JWT |
//! | `GET/PATCH /accounts/{id}`, `/accounts/{id}/members...`, `/accounts/{id}/invites/{id}` | account + members | read / members |
//! | `GET /accounts/invites/{token}`, `POST /accounts/invites/{token}/accept` | invitation link | none / session JWT |
//! | `GET /usage?from&to`, `GET /audit-log` | metering + audit | read |
//! | `GET /healthz`, `GET|POST /unsubscribe/{token}`, `GET /track/...` | public | none |

pub mod alerts;
pub mod auth;
pub mod billing;
pub mod client_ip;
pub mod dashboard;
pub mod env;
pub mod error;
pub mod inbound;
pub mod jwt;
pub mod oci;
pub mod routes;
pub mod state;
pub mod submit;
pub mod transport;
pub mod views;

use axum::extract::DefaultBodyLimit;
use axum::Router;
use tower_http::trace::TraceLayer;

pub use state::AppState;

/// Request body ceiling: 40 MB of attachments plus headroom.
pub const MAX_BODY_BYTES: usize = 48 * 1024 * 1024;

/// Build the application router. `extra` is merged in as-is so sibling crates
/// (the auth router) can be mounted by the binary without this crate knowing
/// about them.
pub fn build_app(state: AppState, extra: Router) -> Router {
    let api = Router::new()
        .merge(routes::emails::router())
        .merge(routes::domains::router())
        .merge(routes::api_keys::router())
        .merge(routes::webhooks::router())
        .merge(routes::suppressions::router())
        .merge(routes::accounts::router())
        .merge(routes::members::router())
        .merge(routes::usage::router())
        .merge(routes::admin::router())
        .merge(billing::router())
        .merge(routes::public::router())
        .fallback(|| async { error::ApiError::not_found() })
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state);
    api.merge(extra).layer(TraceLayer::new_for_http())
}
