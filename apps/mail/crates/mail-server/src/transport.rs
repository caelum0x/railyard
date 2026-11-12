//! Outbound transport selection (`MAIL_TRANSPORT`).
//!
//! | Value | What runs |
//! |---|---|
//! | `relay-pool` (default) | `mail_mta::RelayPool`: OCI Email Delivery primary + optional secondary/tertiary relays, health probes, failover, per-relay quotas (`RELAY_*`, falls back to `SMTP_*`). |
//! | `relay` | the legacy single lettre smarthost (`SMTP_*`). |
//! | `direct` | our own direct-to-MX MTA. Code-complete in `mail-mta` but parked: no host of ours may use outbound port 25 (owner, 2026-11-13). |

use std::sync::Arc;

use anyhow::{bail, Context};
use mail_core::{RelayTransport, SmtpConfig};
use mail_mta::RelayPool;
use mail_types::Transport;

use crate::env;

/// The transport plus what the rest of the server wants to know about it.
pub struct Outbound {
    pub transport: Arc<dyn Transport>,
    /// Set for `relay-pool`, so `/healthz` can report relay health.
    pub relay_pool: Option<Arc<RelayPool>>,
    /// Whether a 250 from the transport means `delivered` (final hop) or
    /// only `sent` (relay).
    pub final_hop: bool,
}

fn smtp_config() -> anyhow::Result<SmtpConfig> {
    let host = env::required("SMTP_HOST")?;
    let port = env::or("SMTP_PORT", "587")
        .parse::<u16>()
        .context("SMTP_PORT must be a port number")?;
    let tls = !matches!(
        std::env::var("SMTP_TLS").ok().as_deref(),
        Some("off" | "false" | "0")
    );
    let username = env::opt("SMTP_USER");
    let password = env::opt("SMTP_PASS");
    if tls && (username.is_none() || password.is_none()) {
        bail!("SMTP_USER and SMTP_PASS must be set for the relay (or SMTP_TLS=off for a local dev sink)");
    }
    Ok(SmtpConfig {
        host,
        port,
        username,
        password,
        tls,
    })
}

/// Build the transport named by `kind`. Must run inside the tokio runtime
/// (the relay pool spawns its health-check loop).
pub fn build(kind: &str) -> anyhow::Result<Outbound> {
    match kind {
        "relay-pool" | "relay_pool" | "pool" => {
            let pool = Arc::new(
                RelayPool::from_env().map_err(|e| anyhow::anyhow!("relay pool: {e}"))?,
            );
            let names: Vec<String> = pool.relays().iter().map(|r| r.cfg.to_string()).collect();
            tracing::info!(relays = ?names, "transport = relay-pool");
            let probe = pool.clone();
            tokio::spawn(async move {
                let up = probe.probe_all().await;
                tracing::info!(up, total = probe.relays().len(), "relay start-up probe");
            });
            pool.spawn_health_checks();
            Ok(Outbound {
                transport: pool.clone(),
                relay_pool: Some(pool),
                final_hop: false,
            })
        }
        "relay" => {
            let cfg = smtp_config()?;
            tracing::info!(host = %cfg.host, port = cfg.port, tls = cfg.tls, "transport = relay (lettre STARTTLS smarthost)");
            Ok(Outbound {
                transport: Arc::new(
                    RelayTransport::new(&cfg).map_err(|e| anyhow::anyhow!(e.to_string()))?,
                ),
                relay_pool: None,
                final_hop: false,
            })
        }
        "direct" => bail!(
            "MAIL_TRANSPORT=direct is parked: no host of ours may use outbound port 25 (owner decision 2026-11-13); use relay-pool"
        ),
        other => bail!("MAIL_TRANSPORT must be `relay-pool`, `relay` or `direct`, got `{other}`"),
    }
}
