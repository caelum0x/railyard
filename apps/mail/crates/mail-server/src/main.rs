//! Binary entry point: sending API + workers + the mounted mail-auth router,
//! one Postgres pool, both migration sets.
//!
//! | Var | Meaning | Default |
//! |-----|---------|---------|
//! | `DATABASE_URL` | Postgres connection string | *required* |
//! | `PUBLIC_BASE_URL` | external base URL for unsubscribe/tracking/invite links | *required* |
//! | `BIND_ADDR` | listen address | `127.0.0.1:8790` |
//! | `SMTP_HOST` / `SMTP_PORT` / `SMTP_USER` / `SMTP_PASS` | relay smarthost (STARTTLS) | host required when `MAIL_TRANSPORT=relay`; port `587` |
//! | `SMTP_TLS` | `off` disables STARTTLS (dev sink only) | `on` |
//! | `MAIL_TRANSPORT` | `relay` (lettre smarthost) or `direct` (mail-mta, mounted by the integrator) | `relay` |
//! | `PUBLIC_BOUNCE_DOMAIN` | VERP return-path domain | `<return_path>.<sender domain>` |
//! | `DKIM_SELECTOR` | DKIM selector | `scribase` |
//! | `SPF_VALUE` | SPF TXT customers publish on the return-path subdomain | `v=spf1 include:rp.oracleemaildelivery.com ~all` |
//! | `RETURN_PATH_MX` | MX host for the return-path subdomain (our inbound) | *(no MX record)* |
//! | `RATE_LIMIT_PER_SECOND` | per-caller request budget | `10` |
//! | `DEV_TRUST_UNVERIFIED_DOMAINS` | `on` sends from unverified domains (dev) | `off` |
//! | `WEBHOOK_ALLOW_PRIVATE` | `on` allows loopback/private webhook URLs (dev) | `off` |
//! | `SYSTEM_FROM_ADDRESS` | `From` for invitation emails (domain of the system account) | *(invites create, no email)* |
//! | `INVITE_TTL_HOURS` | invitation link lifetime | `72` |
//! | `DASHBOARD_JWT_AUDIENCE` | `aud` a session JWT must carry (= the mail-auth project's `jwt_audience`) | `scribase-mail` |
//! | `AUTH_JWKS_URL` | fetch session keys from here instead of the mounted mail-auth key | *(local key)* |
//! | `AUTH_*` | mail-auth settings (see its README); `AUTH_PUBLIC_BASE_URL` defaults to `PUBLIC_BASE_URL` | |
//!
//! Subcommand: `mail-server create-key --name <name> [--permission sending_access]
//! [--domain-id <uuid>] [--account-id <uuid>] [--test]` (system account by default).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context};
use mail_auth::{AuthConfig, AuthState, SigningKeys};
use mail_core::store::NewApiKeyRow;
use mail_core::{apikey, CoreConfig, CoreSender, PgStore, RelayTransport, SmtpConfig, Worker};
use mail_server::build_app;
use mail_server::jwt::JwtVerifier;
use mail_server::state::{AppState, RateLimiter};
use mail_types::{EmailSender, Transport};
use sqlx::postgres::PgPoolOptions;

fn env_required(name: &str) -> anyhow::Result<String> {
    std::env::var(name).with_context(|| format!("{name} must be set"))
}

fn env_opt(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn env_or(name: &str, default: &str) -> String {
    env_opt(name).unwrap_or_else(|| default.to_string())
}

fn env_flag(name: &str) -> bool {
    matches!(
        env_opt(name).map(|v| v.to_ascii_lowercase()).as_deref(),
        Some("on" | "true" | "1" | "yes")
    )
}

fn core_config(transport: &str) -> anyhow::Result<CoreConfig> {
    let public_base_url = env_required("PUBLIC_BASE_URL")?
        .trim_end_matches('/')
        .to_string();
    if !public_base_url.starts_with("http://") && !public_base_url.starts_with("https://") {
        bail!("PUBLIC_BASE_URL must start with http:// or https://");
    }
    Ok(CoreConfig {
        public_base_url,
        bounce_domain: env_opt("PUBLIC_BOUNCE_DOMAIN"),
        dkim_selector: env_or("DKIM_SELECTOR", "scribase"),
        spf_value: env_or(
            "SPF_VALUE",
            "v=spf1 include:rp.oracleemaildelivery.com ~all",
        ),
        return_path_mx: env_opt("RETURN_PATH_MX"),
        trust_unverified_domains: env_flag("DEV_TRUST_UNVERIFIED_DOMAINS"),
        allow_private_webhooks: env_flag("WEBHOOK_ALLOW_PRIVATE"),
        transport_is_final_hop: transport == "direct",
    })
}

fn smtp_config() -> anyhow::Result<SmtpConfig> {
    let host = env_required("SMTP_HOST")?;
    let port = env_or("SMTP_PORT", "587")
        .parse::<u16>()
        .context("SMTP_PORT must be a port number")?;
    let tls = !matches!(
        std::env::var("SMTP_TLS").ok().as_deref(),
        Some("off" | "false" | "0")
    );
    let username = env_opt("SMTP_USER");
    let password = env_opt("SMTP_PASS");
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

/// Pick the outbound transport. `direct` is the slot for `mail-mta`, which the
/// integrating session wires in; until then it is a clear startup error.
fn build_transport(kind: &str) -> anyhow::Result<Arc<dyn Transport>> {
    match kind {
        "relay" => {
            let cfg = smtp_config()?;
            tracing::info!(host = %cfg.host, port = cfg.port, tls = cfg.tls, "transport = relay (lettre STARTTLS smarthost)");
            Ok(Arc::new(
                RelayTransport::new(&cfg).map_err(|e| anyhow::anyhow!(e.to_string()))?,
            ))
        }
        "direct" => {
            bail!("MAIL_TRANSPORT=direct requires the mail-mta transport to be mounted in main.rs")
        }
        other => bail!("MAIL_TRANSPORT must be `relay` or `direct`, got `{other}`"),
    }
}

/// `create-key --name X [--permission P] [--domain-id D] [--account-id A] [--test]`
async fn create_key(store: &PgStore, args: &[String]) -> anyhow::Result<()> {
    let arg = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let name = arg("--name").context("usage: mail-server create-key --name <name> [--permission full_access|sending_access] [--domain-id <uuid>] [--account-id <uuid>] [--test]")?;
    let permission = arg("--permission").unwrap_or_else(|| "full_access".into());
    if !matches!(permission.as_str(), "full_access" | "sending_access") {
        bail!("--permission must be full_access or sending_access");
    }
    let parse_uuid = |flag: &str| -> anyhow::Result<Option<uuid::Uuid>> {
        arg(flag)
            .map(|raw| {
                raw.parse::<uuid::Uuid>()
                    .with_context(|| format!("{flag} must be a UUID"))
            })
            .transpose()
    };
    let domain_id = parse_uuid("--domain-id")?;
    let account_id = parse_uuid("--account-id")?.unwrap_or(mail_core::SYSTEM_ACCOUNT_ID);
    let is_test = args.iter().any(|a| a == "--test");
    let generated = apikey::generate_with(is_test);
    let key = store
        .insert_api_key(NewApiKeyRow {
            account_id,
            name: &name,
            hash: &generated.hash,
            prefix: &generated.prefix,
            permission: &permission,
            domain_id,
            is_test,
        })
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    println!("id:         {}", key.id);
    println!("account:    {}", key.account_id);
    println!("name:       {}", key.name);
    println!("permission: {}", key.permission);
    println!("mode:       {}", if key.is_test { "test" } else { "live" });
    println!("token:      {}", generated.token);
    println!("(shown once; only its SHA-256 is stored)");
    Ok(())
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Connect to Postgres and run both migration sets (mail-core, mail-auth).
async fn connect_store() -> anyhow::Result<PgStore> {
    let database_url = env_required("DATABASE_URL")?;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&database_url)
        .await
        .context("connecting to Postgres")?;
    let store = PgStore::new(pool.clone());
    store
        .migrate()
        .await
        .map_err(|e| anyhow::anyhow!("running mail-core migrations: {e}"))?;
    mail_auth::migrate(&pool)
        .await
        .context("running mail-auth migrations")?;
    Ok(store)
}

/// mail-auth settings: `AUTH_*` env, with the link base defaulting to ours.
fn auth_config(cfg: &CoreConfig) -> anyhow::Result<AuthConfig> {
    let mut auth_cfg = AuthConfig::from_env().context("mail-auth config")?;
    if env_opt("AUTH_PUBLIC_BASE_URL").is_none() {
        auth_cfg.public_base_url = cfg.public_base_url.clone();
    }
    if auth_cfg.admin_token.is_none() {
        tracing::warn!("AUTH_ADMIN_TOKEN not set: /auth/admin/* answers 503");
    }
    Ok(auth_cfg)
}

/// Session-JWT verifier: remote JWKS when `AUTH_JWKS_URL` is set, else the
/// mounted mail-auth key.
async fn jwt_verifier(
    local_jwks: &serde_json::Value,
    issuer: &str,
) -> anyhow::Result<Arc<JwtVerifier>> {
    let audience = env_or("DASHBOARD_JWT_AUDIENCE", "scribase-mail");
    let verifier = match env_opt("AUTH_JWKS_URL") {
        Some(url) => {
            tracing::info!(%url, %audience, "session JWTs verified against remote JWKS");
            JwtVerifier::from_url(&audience, Some(issuer), &url).await
        }
        None => {
            tracing::info!(%audience, "session JWTs verified against the mounted mail-auth key");
            JwtVerifier::from_jwks(&audience, Some(issuer), local_jwks)
        }
    }
    .map_err(|e| anyhow::anyhow!("session JWT verifier: {e}"))?;
    Ok(Arc::new(verifier))
}

/// Build state from env, spawning the send and webhook workers, and the
/// mail-auth router sharing the same pool and `CoreSender`.
async fn build_state(store: PgStore) -> anyhow::Result<(AppState, axum::Router)> {
    let transport_kind = env_or("MAIL_TRANSPORT", "relay");
    let cfg = Arc::new(core_config(&transport_kind)?);
    let transport = build_transport(&transport_kind)?;
    let secret = mail_core::load_signing_secret(&store)
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let rate = env_or("RATE_LIMIT_PER_SECOND", "10")
        .parse::<f64>()
        .context("RATE_LIMIT_PER_SECOND must be a number")?;
    let invite_hours = env_or("INVITE_TTL_HOURS", "72")
        .parse::<u64>()
        .context("INVITE_TTL_HOURS must be a number")?;

    tokio::spawn(Worker::new(store.clone(), cfg.clone(), secret.clone(), transport).run());
    tokio::spawn(mail_core::webhooks::run_delivery_worker(store.clone()));

    let auth_cfg = auth_config(&cfg)?;
    let keys = SigningKeys::from_env_or_generate(AuthConfig::is_production())
        .context("mail-auth signing key")?;
    let jwt = jwt_verifier(&keys.jwks(), &auth_cfg.issuer).await?;
    let sender: Arc<dyn EmailSender> = Arc::new(CoreSender::new(store.clone(), cfg.clone()));
    let auth_router =
        mail_auth::router(AuthState::new(store.pool().clone(), sender, keys, auth_cfg));

    let state = AppState {
        store,
        cfg,
        secret,
        limiter: RateLimiter::new(rate),
        jwt: Some(jwt),
        system_from: env_opt("SYSTEM_FROM_ADDRESS"),
        invite_ttl: Duration::from_secs(invite_hours * 3600),
    };
    Ok((state, auth_router))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let store = connect_store().await?;

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("create-key") {
        return create_key(&store, &args[1..]).await;
    }

    let (state, auth_router) = build_state(store).await?;
    let cfg = state.cfg.clone();
    let app = build_app(state, auth_router);

    let bind = env_or("BIND_ADDR", "127.0.0.1:8790");
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!(%bind, public_base_url = %cfg.public_base_url, dev_trust_unverified = cfg.trust_unverified_domains, "scribase mail listening (api + auth)");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutting down");
    })
    .await
    .context("serving")?;
    Ok(())
}
