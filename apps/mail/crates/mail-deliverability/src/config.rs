//! Environment configuration.
//!
//! | Var | Meaning | Default |
//! |-----|---------|---------|
//! | `DATABASE_URL` | Postgres with mail-core's tables | *required* |
//! | `BIND_ADDR` | HTTP listen address for `/status` | `127.0.0.1:8791` |
//! | `DLV_RESOLVER` | comma list of DNS servers (`ip` or `ip:port`). Spamhaus refuses public resolvers (1.1.1.1, 8.8.8.8): use the LAN/ISP/OCI resolver | system resolver |
//! | `DLV_SENDING_IPS` | comma list of our sending IPs | *(none)* |
//! | `DLV_DOMAINS` | comma list of our domains; merged with `mail_domains` | *(none)* |
//! | `DKIM_SELECTOR` | selector for domains not in `mail_domains` | `scribase` |
//! | `DLV_SPAMHAUS_DQS_KEY` | Spamhaus DQS key: switches ZEN/DBL to `dq.spamhaus.net` | *(public zones)* |
//! | `DLV_BLOCKLISTS` | override lists: `Name=zone=ip\|domain,...` | built-in set |
//! | `DLV_ALERT_WEBHOOK_URLS` | comma list of webhook URLs | *(none)* |
//! | `DLV_ALERT_EMAIL_TO` / `DLV_ALERT_EMAIL_FROM` | alert mail addresses | *(no email)* |
//! | `DLV_ALERT_SMTP_HOST/PORT/USER/PASS/TLS` | SMTP sender (`TLS=off` for a local sink) | port 587, TLS on |
//! | `DLV_ALERT_HTTP_URL` / `DLV_ALERT_HTTP_TOKEN` | HTTP sender: Resend-shaped `POST /emails` with Bearer token | *(none)* |
//! | `GOOGLE_POSTMASTER_SA_JSON` | service-account JSON (inline or `@/path`) | *(Postmaster disabled)* |
//! | `GOOGLE_POSTMASTER_CLIENT_ID/CLIENT_SECRET/REFRESH_TOKEN` | OAuth refresh-token alternative | *(disabled)* |
//! | `GOOGLE_POSTMASTER_DOMAINS` | domains registered in Postmaster Tools | `DLV_DOMAINS` |
//! | `DLV_INTERVAL_BLOCKLIST/AUTH/STATS/DMARC/POSTMASTER` | seconds between runs | 3600/3600/300/3600/21600 |
//! | `DLV_COMPLAINT_RATE` / `DLV_BOUNCE_RATE` | alert thresholds (fractions) | `0.001` / `0.04` |
//! | `DLV_BACKLOG_SECS` | queue backlog age threshold | `600` |
//! | `DLV_MIN_SAMPLE` | minimum 24h sends before rate alerts fire | `20` |
//! | `DLV_STATUS_MIN_VOLUME` | minimum 30-day sends before the public page shows rates | `100` |
//! | `DLV_STATUS_CACHE_SECS` | `/status` cache | `60` |

use std::net::{IpAddr, SocketAddr};

use crate::error::{DlvError, Result};

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
    pub resolvers: Vec<SocketAddr>,
    pub sending_ips: Vec<IpAddr>,
    pub domains: Vec<String>,
    pub dkim_selector: String,
    pub spamhaus_dqs_key: Option<String>,
    pub blocklists_override: Option<String>,
    pub alert: AlertConfig,
    pub postmaster: Option<PostmasterConfig>,
    pub intervals: Intervals,
    pub thresholds: Thresholds,
    pub status_min_volume: i64,
    pub status_cache_secs: u64,
}

#[derive(Debug, Clone, Default)]
pub struct AlertConfig {
    pub webhook_urls: Vec<String>,
    pub email: Option<EmailAlert>,
}

#[derive(Debug, Clone)]
pub struct EmailAlert {
    pub to: String,
    pub from: String,
    pub sender: EmailSender,
}

#[derive(Debug, Clone)]
pub enum EmailSender {
    Smtp {
        host: String,
        port: u16,
        user: Option<String>,
        pass: Option<String>,
        tls: bool,
    },
    Http {
        url: String,
        token: String,
    },
}

#[derive(Debug, Clone)]
pub struct PostmasterConfig {
    pub creds: PostmasterCreds,
    pub domains: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum PostmasterCreds {
    ServiceAccount { json: String },
    RefreshToken {
        client_id: String,
        client_secret: String,
        refresh_token: String,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Intervals {
    pub blocklist_secs: u64,
    pub auth_secs: u64,
    pub stats_secs: u64,
    pub dmarc_secs: u64,
    pub postmaster_secs: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Thresholds {
    pub complaint_rate: f64,
    pub bounce_rate: f64,
    pub backlog_secs: f64,
    pub min_sample: i64,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn list(name: &str) -> Vec<String> {
    var(name)
        .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

fn num<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match var(name) {
        None => Ok(default),
        Some(v) => v
            .parse()
            .map_err(|_| DlvError::Config(format!("{name}={v} is not a valid number"))),
    }
}

fn flag_on(name: &str, default: bool) -> bool {
    match var(name).map(|v| v.to_ascii_lowercase()) {
        Some(v) => !matches!(v.as_str(), "off" | "false" | "0" | "no"),
        None => default,
    }
}

fn parse_resolver(entry: &str) -> Result<SocketAddr> {
    if let Ok(sa) = entry.parse::<SocketAddr>() {
        return Ok(sa);
    }
    entry
        .parse::<IpAddr>()
        .map(|ip| SocketAddr::new(ip, 53))
        .map_err(|_| DlvError::Config(format!("DLV_RESOLVER entry `{entry}` is not ip or ip:port")))
}

fn alert_config() -> Result<AlertConfig> {
    let webhook_urls = list("DLV_ALERT_WEBHOOK_URLS");
    let email = match (var("DLV_ALERT_EMAIL_TO"), var("DLV_ALERT_EMAIL_FROM")) {
        (Some(to), Some(from)) => {
            let sender = if let Some(host) = var("DLV_ALERT_SMTP_HOST") {
                EmailSender::Smtp {
                    host,
                    port: num("DLV_ALERT_SMTP_PORT", 587u16)?,
                    user: var("DLV_ALERT_SMTP_USER"),
                    pass: var("DLV_ALERT_SMTP_PASS"),
                    tls: flag_on("DLV_ALERT_SMTP_TLS", true),
                }
            } else if let Some(url) = var("DLV_ALERT_HTTP_URL") {
                EmailSender::Http {
                    url,
                    token: var("DLV_ALERT_HTTP_TOKEN").unwrap_or_default(),
                }
            } else {
                return Err(DlvError::Config(
                    "DLV_ALERT_EMAIL_TO set but neither DLV_ALERT_SMTP_HOST nor DLV_ALERT_HTTP_URL is".into(),
                ));
            };
            Some(EmailAlert { to, from, sender })
        }
        (None, None) => None,
        _ => {
            return Err(DlvError::Config(
                "DLV_ALERT_EMAIL_TO and DLV_ALERT_EMAIL_FROM must be set together".into(),
            ))
        }
    };
    Ok(AlertConfig { webhook_urls, email })
}

fn postmaster_config(domains: &[String]) -> Result<Option<PostmasterConfig>> {
    let pm_domains = {
        let d = list("GOOGLE_POSTMASTER_DOMAINS");
        if d.is_empty() {
            domains.to_vec()
        } else {
            d
        }
    };
    if let Some(raw) = var("GOOGLE_POSTMASTER_SA_JSON") {
        let json = match raw.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path).map_err(|e| {
                DlvError::Config(format!("GOOGLE_POSTMASTER_SA_JSON file {path}: {e}"))
            })?,
            None => raw,
        };
        return Ok(Some(PostmasterConfig {
            creds: PostmasterCreds::ServiceAccount { json },
            domains: pm_domains,
        }));
    }
    match (
        var("GOOGLE_POSTMASTER_CLIENT_ID"),
        var("GOOGLE_POSTMASTER_CLIENT_SECRET"),
        var("GOOGLE_POSTMASTER_REFRESH_TOKEN"),
    ) {
        (Some(client_id), Some(client_secret), Some(refresh_token)) => Ok(Some(PostmasterConfig {
            creds: PostmasterCreds::RefreshToken {
                client_id,
                client_secret,
                refresh_token,
            },
            domains: pm_domains,
        })),
        (None, None, None) => Ok(None),
        _ => Err(DlvError::Config(
            "GOOGLE_POSTMASTER_CLIENT_ID, _CLIENT_SECRET and _REFRESH_TOKEN must be set together".into(),
        )),
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let database_url =
            var("DATABASE_URL").ok_or_else(|| DlvError::Config("DATABASE_URL must be set".into()))?;
        let resolvers = list("DLV_RESOLVER")
            .iter()
            .map(|e| parse_resolver(e))
            .collect::<Result<Vec<_>>>()?;
        let sending_ips = list("DLV_SENDING_IPS")
            .iter()
            .map(|e| {
                e.parse::<IpAddr>()
                    .map_err(|_| DlvError::Config(format!("DLV_SENDING_IPS entry `{e}` is not an IP")))
            })
            .collect::<Result<Vec<_>>>()?;
        let domains: Vec<String> = list("DLV_DOMAINS").into_iter().map(|d| d.to_ascii_lowercase()).collect();
        Ok(Self {
            database_url,
            bind_addr: var("BIND_ADDR").unwrap_or_else(|| "127.0.0.1:8791".into()),
            resolvers,
            sending_ips,
            dkim_selector: var("DKIM_SELECTOR").unwrap_or_else(|| "scribase".into()),
            spamhaus_dqs_key: var("DLV_SPAMHAUS_DQS_KEY"),
            blocklists_override: var("DLV_BLOCKLISTS"),
            alert: alert_config()?,
            postmaster: postmaster_config(&domains)?,
            intervals: Intervals {
                blocklist_secs: num("DLV_INTERVAL_BLOCKLIST", 3600)?,
                auth_secs: num("DLV_INTERVAL_AUTH", 3600)?,
                stats_secs: num("DLV_INTERVAL_STATS", 300)?,
                dmarc_secs: num("DLV_INTERVAL_DMARC", 3600)?,
                postmaster_secs: num("DLV_INTERVAL_POSTMASTER", 21600)?,
            },
            thresholds: Thresholds {
                complaint_rate: num("DLV_COMPLAINT_RATE", 0.001)?,
                bounce_rate: num("DLV_BOUNCE_RATE", 0.04)?,
                backlog_secs: num("DLV_BACKLOG_SECS", 600.0)?,
                min_sample: num("DLV_MIN_SAMPLE", 20)?,
            },
            status_min_volume: num("DLV_STATUS_MIN_VOLUME", 100)?,
            status_cache_secs: num("DLV_STATUS_CACHE_SECS", 60)?,
            domains,
        })
    }
}
