//! `mail-submit` binary: SMTP submission on 587/465 backed by the same
//! Postgres as mail-server. Run mail-server first (it owns migrations and
//! the delivery workers); this process only authenticates and enqueues.
//!
//! Environment: `DATABASE_URL`, `DEV_TRUST_UNVERIFIED_DOMAINS` (dev), the
//! `SUBMIT_*` variables documented in `config.rs`, and the `PUBLIC_BASE_URL`,
//! `DKIM_SELECTOR`, `SPF_VALUE`, `PUBLIC_BOUNCE_DOMAIN`, `RETURN_PATH_MX`
//! values mail-server uses (only `DEV_TRUST_UNVERIFIED_DOMAINS` affects
//! enqueueing; the rest are carried for parity).

use std::sync::Arc;

use anyhow::Context;
use mail_core::{CoreConfig, PgStore};
use mail_submit::{serve, CoreDeps, SubmitConfig};
use sqlx::postgres::PgPoolOptions;

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name)
            .ok()
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("on" | "true" | "1" | "yes")
    )
}

fn core_config() -> CoreConfig {
    CoreConfig {
        public_base_url: env_or("PUBLIC_BASE_URL", "https://mail.scribase.com")
            .trim_end_matches('/')
            .to_string(),
        bounce_domain: std::env::var("PUBLIC_BOUNCE_DOMAIN")
            .ok()
            .filter(|v| !v.is_empty()),
        fixed_return_path: std::env::var("RELAY_RETURN_PATH")
            .ok()
            .filter(|v| !v.is_empty()),
        dkim_selector: env_or("DKIM_SELECTOR", "scribase"),
        spf_value: env_or(
            "SPF_VALUE",
            "v=spf1 include:rp.oracleemaildelivery.com ~all",
        ),
        return_path_mx: std::env::var("RETURN_PATH_MX")
            .ok()
            .filter(|v| !v.is_empty()),
        trust_unverified_domains: env_flag("DEV_TRUST_UNVERIFIED_DOMAINS"),
        allow_private_webhooks: env_flag("WEBHOOK_ALLOW_PRIVATE"),
        transport_is_final_hop: env_or("MAIL_TRANSPORT", "relay") == "direct",
        upgrade_url: env_or("UPGRADE_URL", "https://mail.scribase.com/billing"),
        abuse: mail_core::AbusePolicy::default(),
        url_blocklist_zone: Some(env_or("URL_BLOCKLIST_ZONE", "dbl.spamhaus.org"))
            .filter(|z| !z.eq_ignore_ascii_case("off")),
    }
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let cfg = SubmitConfig::from_env()?;
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&database_url)
        .await
        .context("connecting to Postgres")?;
    let store = PgStore::new(pool);
    store
        .ping()
        .await
        .map_err(|e| anyhow::anyhow!("database not ready (run mail-server first): {e}"))?;
    let deps = CoreDeps {
        store,
        cfg: Arc::new(core_config()),
        // Standalone binary: no OCI control plane wired here. Run
        // mail-server (which owns OCI_ONBOARDING) for sender approval; this
        // process still works, it just relies on mail-server (or the
        // customer's next domain verify) to have approved the sender.
        approver: None,
    };
    tracing::info!(
        hostname = %cfg.hostname,
        starttls = ?cfg.starttls_addr,
        implicit_tls = ?cfg.implicit_tls_addr,
        dev_trust_unverified = deps.cfg.trust_unverified_domains,
        "scribase mail submission starting"
    );
    tokio::select! {
        res = serve(cfg, deps) => res.context("serving")?,
        _ = tokio::signal::ctrl_c() => tracing::info!("shutting down"),
    }
    Ok(())
}
