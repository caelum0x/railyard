//! # mail-deliverability
//!
//! Deliverability monitoring for Scribase Mail. Independent implementation,
//! written without reference to useSend source. Licence: MIT.
//!
//! Jobs (each stored over time in `dlv_*` tables, see `migrations/`):
//! - `blocklist`: sending IPs / domains against DNS blocklists (Spamhaus
//!   refusal codes are `refused`, never `listed`).
//! - `auth_health`: SPF lookup count, DKIM selector vs signing key, DMARC,
//!   MTA-STS, TLS-RPT, BIMI, PTR/FCrDNS.
//! - `stats`: delivered/deferred/bounced/complained per provider, domain and
//!   API key over 1h/24h/7d, plus queue backlog age.
//! - `dmarc_reports`: pass rate per source IP from mail-inbound's tables when
//!   present.
//! - `postmaster`: Google Postmaster Tools API v2 (no-op without credentials).
//!
//! Alerts (`alerts`) fire on state change only and keep history. The public
//! delivery record is served by [`router`] at `/status` and `/status.json`.

pub mod alerts;
pub mod auth_health;
pub mod blocklist;
pub mod config;
pub mod dmarc_reports;
pub mod dns;
pub mod error;
pub mod jobs;
pub mod postmaster;
pub mod state;
pub mod stats;
pub mod status;
pub mod store;

pub use config::Config;
pub use error::{DlvError, Result};
pub use state::AppState;

/// Router with `GET /status` and `GET /status.json`, for mounting into the
/// main mail-server app or serving standalone.
pub fn router(state: AppState) -> axum::Router {
    status::router(state)
}
