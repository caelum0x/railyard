//! Submission server configuration (`SUBMIT_*` environment variables).
//!
//! | Var | Meaning | Default |
//! |-----|---------|---------|
//! | `SUBMIT_HOSTNAME` | name in the 220 banner / EHLO reply | `mail.scribase.com` |
//! | `SUBMIT_STARTTLS_ADDR` | port 587 listener (plain + STARTTLS); empty disables | `0.0.0.0:587` |
//! | `SUBMIT_TLS_ADDR` | port 465 listener (implicit TLS); empty disables | `0.0.0.0:465` |
//! | `SUBMIT_TLS_CERT` / `SUBMIT_TLS_KEY` | PEM certificate chain + private key | *required* |
//! | `SUBMIT_MAX_MESSAGE_BYTES` | SIZE we advertise and enforce | `26214400` (25 MB) |
//! | `SUBMIT_MAX_RECIPIENTS` | RCPT TO per message | `50` |
//! | `SUBMIT_MAX_CONNECTIONS` | concurrent sessions, total | `500` |
//! | `SUBMIT_MAX_CONNECTIONS_PER_IP` | concurrent sessions per client IP | `10` |
//! | `SUBMIT_CONNECTIONS_PER_MINUTE` | new connections per IP per minute | `60` |
//! | `SUBMIT_AUTH_FAILURES` | failed AUTHs per IP before lockout | `5` |
//! | `SUBMIT_AUTH_LOCKOUT_SECS` | lockout length (and failure window) | `900` |
//! | `SUBMIT_COMMAND_TIMEOUT_SECS` | idle time allowed between commands | `300` |

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use crate::error::SubmitError;

#[derive(Debug, Clone)]
pub struct TlsFiles {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SubmitConfig {
    pub hostname: String,
    pub starttls_addr: Option<SocketAddr>,
    pub implicit_tls_addr: Option<SocketAddr>,
    pub tls: TlsFiles,
    pub max_message_bytes: usize,
    pub max_recipients: usize,
    pub max_connections: usize,
    pub max_connections_per_ip: usize,
    pub connections_per_minute: u32,
    pub auth_failures_before_lockout: u32,
    pub auth_lockout: Duration,
    pub command_timeout: Duration,
}

impl SubmitConfig {
    /// Accepted AUTH usernames (case-insensitive). `resend` eases migration.
    pub const USERNAMES: &'static [&'static str] = &["scribase", "resend"];

    pub fn from_env() -> Result<Self, SubmitError> {
        let tls = TlsFiles {
            cert_path: PathBuf::from(required("SUBMIT_TLS_CERT")?),
            key_path: PathBuf::from(required("SUBMIT_TLS_KEY")?),
        };
        let cfg = Self {
            hostname: env_or("SUBMIT_HOSTNAME", "mail.scribase.com"),
            starttls_addr: optional_addr("SUBMIT_STARTTLS_ADDR", Some("0.0.0.0:587"))?,
            implicit_tls_addr: optional_addr("SUBMIT_TLS_ADDR", Some("0.0.0.0:465"))?,
            tls,
            max_message_bytes: parse("SUBMIT_MAX_MESSAGE_BYTES", 25 * 1024 * 1024)?,
            max_recipients: parse("SUBMIT_MAX_RECIPIENTS", 50)?,
            max_connections: parse("SUBMIT_MAX_CONNECTIONS", 500)?,
            max_connections_per_ip: parse("SUBMIT_MAX_CONNECTIONS_PER_IP", 10)?,
            connections_per_minute: parse("SUBMIT_CONNECTIONS_PER_MINUTE", 60)?,
            auth_failures_before_lockout: parse("SUBMIT_AUTH_FAILURES", 5)?,
            auth_lockout: Duration::from_secs(parse("SUBMIT_AUTH_LOCKOUT_SECS", 900)?),
            command_timeout: Duration::from_secs(parse("SUBMIT_COMMAND_TIMEOUT_SECS", 300)?),
        };
        if cfg.starttls_addr.is_none() && cfg.implicit_tls_addr.is_none() {
            return Err(SubmitError::Config(
                "SUBMIT_STARTTLS_ADDR and SUBMIT_TLS_ADDR are both empty; nothing to listen on"
                    .into(),
            ));
        }
        Ok(cfg)
    }
}

fn required(name: &str) -> Result<String, SubmitError> {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| SubmitError::Config(format!("{name} must be set")))
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// `Some(addr)` unless the variable is set to an empty string (disabled).
fn optional_addr(name: &str, default: Option<&str>) -> Result<Option<SocketAddr>, SubmitError> {
    let raw = match std::env::var(name) {
        Ok(v) => v,
        Err(_) => default.map(str::to_string).unwrap_or_default(),
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    raw.parse::<SocketAddr>()
        .map(Some)
        .map_err(|e| SubmitError::Config(format!("{name}={raw}: {e}")))
}

fn parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T, SubmitError>
where
    T::Err: std::fmt::Display,
{
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => v
            .trim()
            .parse::<T>()
            .map_err(|e| SubmitError::Config(format!("{name}={v}: {e}"))),
        _ => Ok(default),
    }
}
