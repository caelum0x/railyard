//! Inbound MX configuration from `INBOUND_*` environment variables.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use crate::error::InboundError;

/// Where accepted messages and parsed reports are kept.
#[derive(Debug, Clone)]
pub enum Storage {
    Postgres(String),
    Dir(PathBuf),
    /// Nothing is persisted; only the sink sees messages (dev).
    None,
}

#[derive(Debug, Clone)]
pub struct TlsFiles {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct InboundConfig {
    pub listen: SocketAddr,
    /// Our name in the 220 banner, EHLO reply and Received header.
    pub hostname: String,
    /// Domains we accept mail for. Everything else is `550 5.7.1 relaying denied`.
    pub domains: Vec<String>,
    /// Domains whose ordinary mailboxes are accepted and stored.
    /// Report addresses (bounces+, dmarc, tls-rpt, postmaster, abuse) work for all `domains`.
    pub receive_domains: Vec<String>,
    pub tls: Option<TlsFiles>,
    pub max_message_size: usize,
    pub max_connections: usize,
    pub max_connections_per_ip: usize,
    /// New connections per IP per minute before we answer 421.
    pub rate_per_minute: u32,
    pub max_recipients: usize,
    pub max_errors: u32,
    pub greylisting: bool,
    pub greylist_delay: Duration,
    pub command_timeout: Duration,
    pub data_timeout: Duration,
    pub storage: Storage,
    /// File with `name TXT value` lines seeded into the DNS cache (dev only).
    pub dns_overrides_file: Option<PathBuf>,
    pub bounce_local_prefix: String,
    pub dmarc_local: String,
    pub tlsrpt_local: String,
}

fn env_opt(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn env_parse<T: FromStr>(name: &str, default: T) -> Result<T, InboundError> {
    match env_opt(name) {
        None => Ok(default),
        Some(v) => v
            .parse::<T>()
            .map_err(|_| InboundError::Config(format!("{name}={v:?} is not valid"))),
    }
}

fn env_bool(name: &str, default: bool) -> bool {
    match env_opt(name).as_deref() {
        Some("1") | Some("true") | Some("yes") | Some("on") => true,
        Some("0") | Some("false") | Some("no") | Some("off") => false,
        _ => default,
    }
}

fn split_domains(v: &str) -> Vec<String> {
    v.split(',')
        .map(|d| d.trim().trim_end_matches('.').to_lowercase())
        .filter(|d| !d.is_empty())
        .collect()
}

impl InboundConfig {
    pub fn from_env() -> Result<Self, InboundError> {
        let domains = split_domains(
            &env_opt("INBOUND_DOMAINS")
                .ok_or_else(|| InboundError::Config("INBOUND_DOMAINS is required".into()))?,
        );
        if domains.is_empty() {
            return Err(InboundError::Config("INBOUND_DOMAINS has no domains".into()));
        }
        let receive_domains = env_opt("INBOUND_RECEIVE_DOMAINS")
            .map(|v| split_domains(&v))
            .unwrap_or_else(|| domains.clone());
        let tls = match (env_opt("INBOUND_TLS_CERT"), env_opt("INBOUND_TLS_KEY")) {
            (Some(c), Some(k)) => Some(TlsFiles {
                cert_path: PathBuf::from(c),
                key_path: PathBuf::from(k),
            }),
            (None, None) => None,
            _ => return Err(InboundError::Config("set both INBOUND_TLS_CERT and INBOUND_TLS_KEY".into())),
        };
        let storage = match (env_opt("DATABASE_URL"), env_opt("INBOUND_STORE_DIR")) {
            (_, Some(dir)) => Storage::Dir(PathBuf::from(dir)),
            (Some(url), None) => Storage::Postgres(url),
            (None, None) => Storage::None,
        };
        Ok(InboundConfig {
            listen: env_parse("INBOUND_LISTEN", "127.0.0.1:2525".parse().map_err(|_| InboundError::Config("default listen".into()))?)?,
            hostname: env_opt("INBOUND_HOSTNAME").unwrap_or_else(|| format!("mx.{}", domains[0])),
            domains,
            receive_domains,
            tls,
            max_message_size: env_parse("INBOUND_MAX_SIZE", 25 * 1024 * 1024)?,
            max_connections: env_parse("INBOUND_MAX_CONNECTIONS", 200)?,
            max_connections_per_ip: env_parse("INBOUND_MAX_CONNECTIONS_PER_IP", 10)?,
            rate_per_minute: env_parse("INBOUND_RATE_PER_MIN", 60)?,
            max_recipients: env_parse("INBOUND_MAX_RCPT", 100)?,
            max_errors: env_parse("INBOUND_MAX_ERRORS", 10)?,
            greylisting: env_bool("INBOUND_GREYLIST", false),
            greylist_delay: Duration::from_secs(env_parse("INBOUND_GREYLIST_DELAY_SECS", 300)?),
            command_timeout: Duration::from_secs(env_parse("INBOUND_COMMAND_TIMEOUT_SECS", 300)?),
            data_timeout: Duration::from_secs(env_parse("INBOUND_DATA_TIMEOUT_SECS", 600)?),
            storage,
            dns_overrides_file: env_opt("INBOUND_DNS_OVERRIDES_FILE").map(PathBuf::from),
            bounce_local_prefix: env_opt("INBOUND_BOUNCE_PREFIX").unwrap_or_else(|| "bounces".into()),
            dmarc_local: env_opt("INBOUND_DMARC_LOCAL").unwrap_or_else(|| "dmarc".into()),
            tlsrpt_local: env_opt("INBOUND_TLSRPT_LOCAL").unwrap_or_else(|| "tls-rpt".into()),
        })
    }

    pub fn accepts_domain(&self, domain: &str) -> bool {
        let d = domain.trim_end_matches('.').to_lowercase();
        self.domains.contains(&d)
    }

    pub fn receives_mail_for(&self, domain: &str) -> bool {
        let d = domain.trim_end_matches('.').to_lowercase();
        self.receive_domains.contains(&d)
    }
}
