//! MTA configuration, loadable from environment variables (all `MTA_*`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::MtaError;

/// Per-phase timeouts. Defaults follow RFC 5321 §4.5.3.2.
#[derive(Debug, Clone)]
pub struct SmtpTimeouts {
    pub connect: Duration,
    pub greeting: Duration,
    pub ehlo: Duration,
    pub starttls: Duration,
    pub mail: Duration,
    pub rcpt: Duration,
    pub data_init: Duration,
    pub data_block: Duration,
    pub data_term: Duration,
    pub quit: Duration,
}

impl Default for SmtpTimeouts {
    fn default() -> Self {
        SmtpTimeouts {
            connect: Duration::from_secs(30),
            greeting: Duration::from_secs(300),
            ehlo: Duration::from_secs(300),
            starttls: Duration::from_secs(120),
            mail: Duration::from_secs(300),
            rcpt: Duration::from_secs(300),
            data_init: Duration::from_secs(120),
            data_block: Duration::from_secs(180),
            data_term: Duration::from_secs(600),
            quit: Duration::from_secs(30),
        }
    }
}

/// Throttle profile for one receiving provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderProfile {
    pub name: String,
    pub max_connections: usize,
    pub max_messages_per_connection: u32,
    pub max_recipients_per_message: usize,
    pub min_send_interval_ms: u64,
    /// Hourly cap per destination domain; `None` is unlimited.
    pub max_per_hour: Option<u32>,
    /// Recipient domains that use this profile.
    pub domains: Vec<String>,
    /// MX hostname suffixes that use this profile (hosted mailboxes).
    pub mx_suffixes: Vec<String>,
}

impl ProviderProfile {
    fn new(name: &str, conns: usize, per_conn: u32, rcpts: usize, interval_ms: u64) -> Self {
        ProviderProfile {
            name: name.to_owned(),
            max_connections: conns,
            max_messages_per_connection: per_conn,
            max_recipients_per_message: rcpts,
            min_send_interval_ms: interval_ms,
            max_per_hour: None,
            domains: Vec::new(),
            mx_suffixes: Vec::new(),
        }
    }

    fn with_domains(mut self, domains: &[&str], mx_suffixes: &[&str]) -> Self {
        self.domains = domains.iter().map(|d| d.to_string()).collect();
        self.mx_suffixes = mx_suffixes.iter().map(|d| d.to_string()).collect();
        self
    }

    pub fn min_send_interval(&self) -> Duration {
        Duration::from_millis(self.min_send_interval_ms)
    }

    /// Applies `key=value,...` overrides (max_connections, max_messages_per_connection,
    /// max_rcpt, min_interval_ms, max_per_hour).
    fn apply_overrides(mut self, spec: &str) -> Result<Self, MtaError> {
        for kv in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (k, v) = kv
                .split_once('=')
                .ok_or_else(|| MtaError::Config(format!("bad profile setting {kv:?}")))?;
            let n: u64 = v
                .trim()
                .parse()
                .map_err(|_| MtaError::Config(format!("bad number in {kv:?}")))?;
            match k.trim() {
                "max_connections" => self.max_connections = n.max(1) as usize,
                "max_messages_per_connection" => self.max_messages_per_connection = n.max(1) as u32,
                "max_rcpt" => self.max_recipients_per_message = n.max(1) as usize,
                "min_interval_ms" => self.min_send_interval_ms = n,
                "max_per_hour" => self.max_per_hour = (n > 0).then_some(n as u32),
                other => return Err(MtaError::Config(format!("unknown profile key {other:?}"))),
            }
        }
        Ok(self)
    }
}

/// Built-in provider profiles. Conservative; tune via `MTA_PROFILE_<NAME>`.
pub fn default_profiles() -> Vec<ProviderProfile> {
    vec![
        ProviderProfile::new("gmail", 10, 100, 100, 0)
            .with_domains(&["gmail.com", "googlemail.com"], &["google.com", "googlemail.com"]),
        ProviderProfile::new("outlook", 4, 20, 50, 100).with_domains(
            &["outlook.com", "hotmail.com", "live.com", "msn.com", "hotmail.co.uk"],
            &["protection.outlook.com", "olc.protection.outlook.com"],
        ),
        ProviderProfile::new("yahoo", 4, 20, 20, 100).with_domains(
            &["yahoo.com", "ymail.com", "aol.com", "yahoo.co.uk", "rocketmail.com"],
            &["yahoodns.net"],
        ),
    ]
}

/// Full MTA configuration.
#[derive(Debug, Clone)]
pub struct MtaConfig {
    pub ehlo_hostname: String,
    pub source_ip: Option<IpAddr>,
    pub timeouts: SmtpTimeouts,
    /// Accept any server certificate (dev only; still encrypts).
    pub dev_trust_any_cert: bool,
    /// Never fall back to cleartext.
    pub require_tls: bool,
    pub mta_sts_enabled: bool,
    pub dane_enabled: bool,
    pub dnssec_validate: bool,
    /// Dev override: recipient domain → fixed MX socket addresses.
    pub mx_overrides: HashMap<String, Vec<SocketAddr>>,
    pub default_profile: ProviderProfile,
    pub profiles: Vec<ProviderProfile>,
    pub idle_connection_ttl: Duration,
    pub max_message_size: usize,
    pub database_url: Option<String>,
    pub warmup_enabled: bool,
    pub warmup_schedule: Vec<u64>,
    pub tlsrpt_org_name: String,
    pub tlsrpt_contact: String,
}

fn env_opt(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn env_parse<T: FromStr>(name: &str, default: T) -> Result<T, MtaError> {
    match env_opt(name) {
        None => Ok(default),
        Some(v) => v
            .parse::<T>()
            .map_err(|_| MtaError::Config(format!("{name}={v:?} is not valid"))),
    }
}

fn env_bool(name: &str, default: bool) -> bool {
    match env_opt(name).as_deref() {
        Some("1") | Some("true") | Some("yes") | Some("on") => true,
        Some("0") | Some("false") | Some("no") | Some("off") => false,
        _ => default,
    }
}

fn env_secs(name: &str, default: Duration) -> Result<Duration, MtaError> {
    Ok(Duration::from_secs(env_parse(name, default.as_secs())?))
}

/// Default warm-up ramp (messages per day per IP), roughly doubling.
pub const DEFAULT_WARMUP_SCHEDULE: &[u64] = &[
    50, 100, 200, 400, 800, 1_500, 3_000, 6_000, 10_000, 20_000, 40_000, 75_000, 150_000,
    300_000,
];

impl MtaConfig {
    /// Loads from `MTA_*` environment variables.
    pub fn from_env() -> Result<Self, MtaError> {
        let ehlo_hostname = env_opt("MTA_EHLO_HOSTNAME")
            .ok_or_else(|| MtaError::Config("MTA_EHLO_HOSTNAME is required".into()))?;
        let source_ip = match env_opt("MTA_SOURCE_IP") {
            Some(v) => Some(
                v.parse::<IpAddr>()
                    .map_err(|_| MtaError::Config(format!("MTA_SOURCE_IP={v:?} invalid")))?,
            ),
            None => None,
        };
        let mut timeouts = SmtpTimeouts::default();
        timeouts.connect = env_secs("MTA_CONNECT_TIMEOUT_SECS", timeouts.connect)?;
        timeouts.greeting = env_secs("MTA_GREETING_TIMEOUT_SECS", timeouts.greeting)?;
        timeouts.data_term = env_secs("MTA_DATA_TERM_TIMEOUT_SECS", timeouts.data_term)?;

        let mut profiles = default_profiles();
        for p in profiles.iter_mut() {
            let key = p.name.to_uppercase();
            if let Some(spec) = env_opt(&format!("MTA_PROFILE_{key}")) {
                *p = p.clone().apply_overrides(&spec)?;
            }
            if let Some(d) = env_opt(&format!("MTA_PROFILE_{key}_DOMAINS")) {
                p.domains = d.split(',').map(|s| s.trim().to_lowercase()).collect();
            }
            if let Some(s) = env_opt(&format!("MTA_PROFILE_{key}_MX_SUFFIXES")) {
                p.mx_suffixes = s.split(',').map(|s| s.trim().to_lowercase()).collect();
            }
        }
        let mut default_profile = ProviderProfile::new("default", 2, 50, 50, 0);
        if let Some(spec) = env_opt("MTA_PROFILE_DEFAULT") {
            default_profile = default_profile.apply_overrides(&spec)?;
        }

        let warmup_schedule = match env_opt("MTA_WARMUP_SCHEDULE") {
            Some(v) => v
                .split(',')
                .map(|s| s.trim().parse::<u64>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| MtaError::Config("MTA_WARMUP_SCHEDULE must be numbers".into()))?,
            None => DEFAULT_WARMUP_SCHEDULE.to_vec(),
        };

        Ok(MtaConfig {
            ehlo_hostname,
            source_ip,
            timeouts,
            dev_trust_any_cert: env_bool("MTA_TLS_DEV_TRUST_ANY", false),
            require_tls: env_bool("MTA_REQUIRE_TLS", false),
            mta_sts_enabled: env_bool("MTA_STS", true),
            dane_enabled: env_bool("MTA_DANE", false),
            dnssec_validate: env_bool("MTA_DNSSEC", false),
            mx_overrides: parse_mx_overrides(env_opt("MTA_MX_OVERRIDE").as_deref())?,
            default_profile,
            profiles,
            idle_connection_ttl: env_secs("MTA_IDLE_TTL_SECS", Duration::from_secs(60))?,
            max_message_size: env_parse("MTA_MAX_MESSAGE_SIZE", 50 * 1024 * 1024)?,
            database_url: env_opt("DATABASE_URL"),
            warmup_enabled: env_bool("MTA_WARMUP", false),
            warmup_schedule,
            tlsrpt_org_name: env_opt("MTA_TLSRPT_ORG").unwrap_or_else(|| "Scribase Mail".into()),
            tlsrpt_contact: env_opt("MTA_TLSRPT_CONTACT")
                .unwrap_or_else(|| "postmaster@scribase.com".into()),
        })
    }

    /// A local development configuration: trusts any certificate, requires
    /// STARTTLS, skips MTA-STS/DANE, and routes the given domains to fixed
    /// addresses instead of real MX records.
    pub fn dev_local(ehlo_hostname: &str, mx_overrides: HashMap<String, Vec<SocketAddr>>) -> Self {
        MtaConfig {
            ehlo_hostname: ehlo_hostname.to_owned(),
            source_ip: None,
            timeouts: SmtpTimeouts {
                connect: Duration::from_secs(5),
                greeting: Duration::from_secs(10),
                ..SmtpTimeouts::default()
            },
            dev_trust_any_cert: true,
            require_tls: true,
            mta_sts_enabled: false,
            dane_enabled: false,
            dnssec_validate: false,
            mx_overrides,
            default_profile: ProviderProfile::new("default", 2, 50, 50, 0),
            profiles: default_profiles(),
            idle_connection_ttl: Duration::from_secs(30),
            max_message_size: 50 * 1024 * 1024,
            database_url: None,
            warmup_enabled: false,
            warmup_schedule: DEFAULT_WARMUP_SCHEDULE.to_vec(),
            tlsrpt_org_name: "Scribase Mail (dev)".into(),
            tlsrpt_contact: "postmaster@dev.test".into(),
        }
    }

    /// Picks the throttle profile for a recipient domain and its MX hosts.
    pub fn profile_for(&self, domain: &str, mx_hosts: &[String]) -> &ProviderProfile {
        let domain = domain.to_lowercase();
        if let Some(p) = self.profiles.iter().find(|p| p.domains.contains(&domain)) {
            return p;
        }
        for host in mx_hosts {
            let host = host.trim_end_matches('.').to_lowercase();
            if let Some(p) = self.profiles.iter().find(|p| {
                p.mx_suffixes
                    .iter()
                    .any(|s| host == *s || host.ends_with(&format!(".{s}")))
            }) {
                return p;
            }
        }
        &self.default_profile
    }
}

/// Parses `domain=host:port[|host:port],domain2=...`.
fn parse_mx_overrides(spec: Option<&str>) -> Result<HashMap<String, Vec<SocketAddr>>, MtaError> {
    let mut map = HashMap::new();
    let Some(spec) = spec else {
        return Ok(map);
    };
    for entry in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (domain, addrs) = entry
            .split_once('=')
            .ok_or_else(|| MtaError::Config(format!("bad MTA_MX_OVERRIDE entry {entry:?}")))?;
        let parsed = addrs
            .split('|')
            .map(|a| {
                a.trim()
                    .parse::<SocketAddr>()
                    .map_err(|_| MtaError::Config(format!("bad address {a:?} in MTA_MX_OVERRIDE")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        map.insert(domain.trim().to_lowercase(), parsed);
    }
    Ok(map)
}
