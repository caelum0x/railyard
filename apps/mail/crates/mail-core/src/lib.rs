//! # mail-core
//!
//! Scribase Mail domain logic: multi-tenant accounts, the Postgres-backed
//! email queue, DKIM signing, DNS record generation + verification, the SMTP
//! relay transport, test-mode simulation, suppression lists, usage metering,
//! audit log, event log and signed webhooks.
//!
//! Independent implementation, written without reference to useSend source.
//! Wire shapes follow Resend's public API documentation; the mail formats
//! follow RFC 5321/5322 (SMTP/IMF), RFC 6376 (DKIM) and RFC 8058 (one-click
//! unsubscribe).

pub mod account;
pub mod address;
pub mod apikey;
pub mod auth;
pub mod config;
pub mod content;
pub mod dkim;
pub mod dns;
pub mod enqueue;
pub mod error;
pub mod events;
pub mod mime;
pub mod model;
pub mod plan;
pub mod policy;
pub mod raw;
pub mod reputation;
pub mod request;
pub mod signup;
pub mod simulate;
pub mod store;
pub mod timefmt;
pub mod tokens;
pub mod tracking;
pub mod transport;
pub mod verp;
pub mod webhooks;
pub mod worker;

pub use account::{Account, AccountTier, Actor, Role, SYSTEM_ACCOUNT_ID};
pub use auth::{authenticate_api_key, KeyContext};
pub use config::{AbusePolicy, CoreConfig};
pub use enqueue::{Caller, CoreSender, SendRequest};
pub use error::{CoreError, Result};
pub use events::{record_inbound_event, InboundDetail, InboundEventKind};
pub use plan::{EffectiveLimits, Plan};
pub use raw::enqueue_raw;
pub use simulate::SimulatedTransport;
pub use store::PgStore;
pub use tokens::SigningSecret;
pub use transport::{RelayTransport, SmtpConfig};
pub use verp::{decode_return_path, encode_return_path};
pub use worker::Worker;

/// Setting key under which the instance signing secret is persisted.
pub const SIGNING_SECRET_KEY: &str = "signing_secret";

/// Load (or create on first boot) the instance signing secret.
pub async fn load_signing_secret(store: &PgStore) -> Result<SigningSecret> {
    let hex = store
        .setting_or_init(SIGNING_SECRET_KEY, apikey::random_hex_32)
        .await?;
    SigningSecret::from_hex(&hex)
        .ok_or_else(|| CoreError::Crypto("stored signing secret is not hex".into()))
}
