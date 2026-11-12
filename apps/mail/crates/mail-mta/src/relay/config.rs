//! Relay pool configuration from `RELAY_*` environment variables.
//!
//! Slots: `RELAY_PRIMARY_*`, `RELAY_SECONDARY_*`, `RELAY_TERTIARY_*`. The
//! primary defaults to OCI Email Delivery in `OCI_REGION` (STARTTLS 587) and
//! falls back to the legacy `SMTP_HOST/PORT/USER/PASS` variables so the
//! existing box1 environment keeps working. A slot is enabled by setting its
//! `_HOST`; the secondary is off until the owner decides to pay for one.

use std::time::Duration;

use crate::config::SmtpTimeouts;
use crate::error::MtaError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayTls {
    /// TLS before the greeting (port 465).
    Implicit,
    /// Cleartext greeting, then STARTTLS (port 587).
    StartTls,
    /// No TLS at all. Only for local sinks; refused for non-loopback hosts.
    None,
}

impl RelayTls {
    fn parse(v: &str) -> Result<Self, MtaError> {
        match v.to_ascii_lowercase().as_str() {
            "implicit" | "tls" | "smtps" => Ok(RelayTls::Implicit),
            "starttls" => Ok(RelayTls::StartTls),
            "none" | "off" | "plain" => Ok(RelayTls::None),
            other => Err(MtaError::Config(format!("unknown relay TLS mode {other:?}"))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Short label used in logs and results, e.g. `oci`, `cloudflare`.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls: RelayTls,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Messages (recipients) per UTC day before this relay is skipped.
    pub daily_quota: Option<u64>,
    /// Largest message this relay accepts, if known.
    pub max_message_size: Option<usize>,
}

impl std::fmt::Display for RelayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}={}:{} ({:?})", self.name, self.host, self.port, self.tls)
    }
}

#[derive(Debug, Clone)]
pub struct RelayPoolConfig {
    pub relays: Vec<RelayConfig>,
    pub ehlo_hostname: String,
    pub timeouts: SmtpTimeouts,
    /// How often the background probe re-checks relays.
    pub health_interval: Duration,
    /// First back-off after a relay-level failure; doubles up to `max_backoff`.
    pub failure_backoff: Duration,
    pub max_backoff: Duration,
    /// Accept any server certificate (local sinks with self-signed certs).
    pub dev_trust_any_cert: bool,
}

fn env_opt(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn env_parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T, MtaError> {
    match env_opt(name) {
        None => Ok(default),
        Some(v) => v.parse::<T>().map_err(|_| MtaError::Config(format!("{name}={v:?} is not valid"))),
    }
}

fn env_bool(name: &str, default: bool) -> bool {
    match env_opt(name).as_deref() {
        Some("1") | Some("true") | Some("yes") | Some("on") => true,
        Some("0") | Some("false") | Some("no") | Some("off") => false,
        _ => default,
    }
}

/// OCI's published `max-emails-day` for a fresh tenancy; override per slot.
pub const OCI_DEFAULT_DAILY_QUOTA: u64 = 50_000;
/// OCI's published `max-message-size` (bytes, including encoded attachments).
pub const OCI_MAX_MESSAGE_SIZE: usize = 2_008_192;

fn slot(prefix: &str, default_host: Option<String>, default_port: u16, default_tls: RelayTls, default_name: &str) -> Result<Option<RelayConfig>, MtaError> {
    let Some(host) = env_opt(&format!("{prefix}_HOST")).or(default_host) else {
        return Ok(None);
    };
    let tls = match env_opt(&format!("{prefix}_TLS")) {
        Some(v) => RelayTls::parse(&v)?,
        None => default_tls,
    };
    let loopback = host == "localhost" || host.starts_with("127.") || host == "::1";
    if tls == RelayTls::None && !loopback {
        return Err(MtaError::Config(format!("{prefix}_TLS=none is only allowed for loopback hosts, not {host}")));
    }
    let quota = env_parse::<u64>(&format!("{prefix}_DAILY_QUOTA"), 0)?;
    let size = env_parse::<usize>(&format!("{prefix}_MAX_MESSAGE_SIZE"), 0)?;
    Ok(Some(RelayConfig {
        name: env_opt(&format!("{prefix}_NAME")).unwrap_or_else(|| default_name.to_owned()),
        host,
        port: env_parse(&format!("{prefix}_PORT"), default_port)?,
        tls,
        username: env_opt(&format!("{prefix}_USER")),
        password: env_opt(&format!("{prefix}_PASS")),
        daily_quota: (quota > 0).then_some(quota),
        max_message_size: (size > 0).then_some(size),
    }))
}

impl RelayPoolConfig {
    pub fn from_env() -> Result<Self, MtaError> {
        let region = env_opt("OCI_REGION").unwrap_or_else(|| "eu-frankfurt-1".into());
        let oci_default = env_opt("SMTP_HOST").or_else(|| Some(format!("smtp.email.{region}.oci.oraclecloud.com")));
        let mut primary = slot("RELAY_PRIMARY", oci_default, env_parse("SMTP_PORT", 587)?, RelayTls::StartTls, "oci")?
            .ok_or_else(|| MtaError::Config("RELAY_PRIMARY_HOST is required".into()))?;
        if primary.username.is_none() {
            primary.username = env_opt("SMTP_USER");
            primary.password = env_opt("SMTP_PASS");
        }
        if primary.daily_quota.is_none() && primary.name == "oci" {
            primary.daily_quota = Some(OCI_DEFAULT_DAILY_QUOTA);
        }
        if primary.max_message_size.is_none() && primary.name == "oci" {
            primary.max_message_size = Some(OCI_MAX_MESSAGE_SIZE);
        }
        let mut relays = vec![primary];
        // Cloudflare Email Sending: smtp.mx.cloudflare.net:465, implicit TLS,
        // user `api_token`, password = API token with "Email Sending: Edit".
        if let Some(s) = slot("RELAY_SECONDARY", None, 465, RelayTls::Implicit, "cloudflare")? {
            relays.push(s);
        }
        if let Some(s) = slot("RELAY_TERTIARY", None, 587, RelayTls::StartTls, "tertiary")? {
            relays.push(s);
        }
        let timeouts = SmtpTimeouts {
            connect: Duration::from_secs(env_parse("RELAY_CONNECT_TIMEOUT_SECS", 10)?),
            greeting: Duration::from_secs(env_parse("RELAY_GREETING_TIMEOUT_SECS", 30)?),
            ehlo: Duration::from_secs(30),
            starttls: Duration::from_secs(30),
            mail: Duration::from_secs(60),
            rcpt: Duration::from_secs(60),
            data_init: Duration::from_secs(60),
            ..SmtpTimeouts::default()
        };
        Ok(RelayPoolConfig {
            relays,
            ehlo_hostname: env_opt("RELAY_EHLO_HOSTNAME")
                .or_else(|| env_opt("MTA_EHLO_HOSTNAME"))
                .unwrap_or_else(|| "mail.scribase.com".into()),
            timeouts,
            health_interval: Duration::from_secs(env_parse("RELAY_HEALTH_INTERVAL_SECS", 60)?),
            failure_backoff: Duration::from_secs(env_parse("RELAY_FAILURE_BACKOFF_SECS", 30)?),
            max_backoff: Duration::from_secs(env_parse("RELAY_MAX_BACKOFF_SECS", 600)?),
            dev_trust_any_cert: env_bool("RELAY_DEV_TRUST_ANY", false),
        })
    }
}
