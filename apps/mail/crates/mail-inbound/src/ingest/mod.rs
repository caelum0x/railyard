//! HTTPS ingest: receive raw RFC 5322 messages over `POST /inbound/raw`
//! instead of port 25. Cloudflare Email Routing delivers to an Email Worker
//! (`workers/inbound-forwarder`), which streams `message.raw` here with an
//! HMAC over a shared secret and a timestamp. The body then takes exactly
//! the same path as a message received over SMTP: authentication headers,
//! recipient routing (DSN → bounce, ARF → complaint, `dmarc@` → aggregate
//! report, `tls-rpt@` → TLS report, mailbox → stored + sink).

pub mod auth;
pub mod server;

pub use server::HttpIngest;

use std::net::SocketAddr;
use std::time::Duration;

use crate::error::InboundError;

#[derive(Debug, Clone)]
pub struct IngestConfig {
    pub listen: SocketAddr,
    /// Shared secret for `X-Scribase-Signature` (HMAC-SHA256). Never logged.
    pub secret: String,
    /// Reject requests whose timestamp is further than this from now.
    pub max_skew: Duration,
    pub max_body: usize,
    /// Signatures are remembered this long to refuse replays.
    pub replay_window: Duration,
}

fn env_opt(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn env_parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T, InboundError> {
    match env_opt(name) {
        None => Ok(default),
        Some(v) => v.parse::<T>().map_err(|_| InboundError::Config(format!("{name}={v:?} is not valid"))),
    }
}

impl IngestConfig {
    /// `INBOUND_HTTP_LISTEN` (default `127.0.0.1:8585`), `INBOUND_HTTP_SECRET`
    /// (required, ≥ 32 chars), `INBOUND_HTTP_MAX_SKEW_SECS` (300),
    /// `INBOUND_HTTP_MAX_SIZE` (= `INBOUND_MAX_SIZE` default 25 MiB).
    pub fn from_env() -> Result<Self, InboundError> {
        let secret = env_opt("INBOUND_HTTP_SECRET")
            .ok_or_else(|| InboundError::Config("INBOUND_HTTP_SECRET is required for the HTTP ingest".into()))?;
        if secret.len() < 32 {
            return Err(InboundError::Config("INBOUND_HTTP_SECRET must be at least 32 characters".into()));
        }
        Ok(IngestConfig {
            listen: env_parse(
                "INBOUND_HTTP_LISTEN",
                "127.0.0.1:8585".parse().map_err(|_| InboundError::Config("default http listen".into()))?,
            )?,
            secret,
            max_skew: Duration::from_secs(env_parse("INBOUND_HTTP_MAX_SKEW_SECS", 300)?),
            max_body: env_parse("INBOUND_HTTP_MAX_SIZE", env_parse("INBOUND_MAX_SIZE", 25 * 1024 * 1024)?)?,
            replay_window: Duration::from_secs(env_parse("INBOUND_HTTP_REPLAY_WINDOW_SECS", 900)?),
        })
    }

    /// Whether the operator asked for the HTTP ingest at all.
    pub fn enabled_by_env() -> bool {
        env_opt("INBOUND_HTTP_LISTEN").is_some() || env_opt("INBOUND_HTTP_SECRET").is_some()
    }
}
