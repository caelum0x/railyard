//! `mail-hooks` binary: serves the hook router alone (dev / sidecar). In
//! production mail-server mounts `mail_hooks::router(state)` instead.
//!
//! Environment: `DATABASE_URL`, `HOOKS_BIND_ADDR` (`127.0.0.1:8793`),
//! `DEV_TRUST_UNVERIFIED_DOMAINS`, `HOOKS_*` (see `config.rs`), plus the
//! `PUBLIC_BASE_URL` etc. mail-server uses (carried for parity).

use std::sync::Arc;

use anyhow::Context;
use mail_core::{CoreConfig, PgStore};
use mail_hooks::{HookState, HooksConfig};
use sqlx::postgres::PgPoolOptions;
use tower_http::trace::TraceLayer;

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
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&database_url)
        .await
        .context("connecting to Postgres")?;
    let store = PgStore::new(pool.clone());
    store
        .ping()
        .await
        .map_err(|e| anyhow::anyhow!("database not ready (run mail-server first): {e}"))?;
    mail_hooks::migrate(&pool)
        .await
        .map_err(|e| anyhow::anyhow!("hook migrations: {e}"))?;

    let core_cfg = Arc::new(core_config());
    let state = HookState::new(store, core_cfg.clone(), HooksConfig::from_env());
    let app = mail_hooks::router(state).layer(TraceLayer::new_for_http());

    let bind = env_or("HOOKS_BIND_ADDR", "127.0.0.1:8793");
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!(%bind, dev_trust_unverified = core_cfg.trust_unverified_domains, "scribase mail hooks listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutting down");
        })
        .await
        .context("serving")?;
    Ok(())
}
