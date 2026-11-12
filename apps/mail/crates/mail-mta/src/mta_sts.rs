//! MTA-STS (RFC 8461): policy discovery via `_mta-sts` TXT, HTTPS policy
//! fetch, caching by `id`/`max_age`, and MX pattern matching.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::ClientConfig;

use crate::dns::MxResolver;
use crate::error::DnsError;
use crate::http::{https_get, HttpError};

/// Upper bound on `max_age` (one year, RFC 8461 §3.2).
const MAX_AGE_CAP: u64 = 31_557_600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StsMode {
    Enforce,
    Testing,
    None,
}

impl StsMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            StsMode::Enforce => "enforce",
            StsMode::Testing => "testing",
            StsMode::None => "none",
        }
    }
}

/// A parsed MTA-STS policy.
#[derive(Debug, Clone)]
pub struct StsPolicy {
    pub id: String,
    pub mode: StsMode,
    pub mx: Vec<String>,
    pub max_age: Duration,
    pub fetched: Instant,
    /// The policy file as served, for TLS-RPT `policy-string`.
    pub raw_lines: Vec<String>,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum StsError {
    #[error("policy fetch failed: {0}")]
    Fetch(String),
    #[error("policy invalid: {0}")]
    Invalid(String),
    #[error("dns failure while discovering policy: {0}")]
    Dns(String),
}

impl StsError {
    /// RFC 8460 `result-type` for TLS-RPT.
    pub fn tlsrpt_result_type(&self) -> &'static str {
        match self {
            StsError::Fetch(_) | StsError::Dns(_) => "sts-policy-fetch-error",
            StsError::Invalid(_) => "sts-policy-invalid",
        }
    }
}

impl StsPolicy {
    /// Parses a policy file body (RFC 8461 §3.2).
    pub fn parse(text: &str, id: &str) -> Result<Self, StsError> {
        let mut version = None;
        let mut mode = None;
        let mut mx = Vec::new();
        let mut max_age = None;
        let mut raw_lines = Vec::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            raw_lines.push(line.to_owned());
            let Some((k, v)) = line.split_once(':') else {
                return Err(StsError::Invalid(format!("line without ':': {line:?}")));
            };
            let v = v.trim();
            match k.trim() {
                "version" => version = Some(v.to_owned()),
                "mode" => {
                    mode = Some(match v {
                        "enforce" => StsMode::Enforce,
                        "testing" => StsMode::Testing,
                        "none" => StsMode::None,
                        other => return Err(StsError::Invalid(format!("unknown mode {other:?}"))),
                    })
                }
                "mx" => mx.push(v.trim_end_matches('.').to_lowercase()),
                "max_age" => {
                    let n: u64 = v
                        .parse()
                        .map_err(|_| StsError::Invalid(format!("bad max_age {v:?}")))?;
                    max_age = Some(n.min(MAX_AGE_CAP));
                }
                _ => {} // unknown keys are ignored for forward compatibility
            }
        }
        if version.as_deref() != Some("STSv1") {
            return Err(StsError::Invalid("missing or unsupported version".into()));
        }
        let mode = mode.ok_or_else(|| StsError::Invalid("missing mode".into()))?;
        let max_age = max_age.ok_or_else(|| StsError::Invalid("missing max_age".into()))?;
        if mode != StsMode::None && mx.is_empty() {
            return Err(StsError::Invalid("no mx entries".into()));
        }
        Ok(StsPolicy {
            id: id.to_owned(),
            mode,
            mx,
            max_age: Duration::from_secs(max_age),
            fetched: Instant::now(),
            raw_lines,
        })
    }

    pub fn is_expired(&self) -> bool {
        self.fetched.elapsed() > self.max_age
    }

    /// MX pattern match (RFC 8461 §4.1): exact, or `*.` matching one left-most label.
    pub fn mx_matches(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_lowercase();
        self.mx.iter().any(|pattern| {
            if let Some(suffix) = pattern.strip_prefix("*.") {
                match host.split_once('.') {
                    Some((label, rest)) => !label.is_empty() && rest == suffix,
                    None => false,
                }
            } else {
                *pattern == host
            }
        })
    }
}

/// Parses the `_mta-sts` TXT record, returning the policy id.
pub fn parse_sts_txt(records: &[String]) -> Option<String> {
    for record in records {
        let mut version_ok = false;
        let mut id = None;
        for part in record.split(';') {
            let Some((k, v)) = part.trim().split_once('=') else {
                continue;
            };
            match k.trim() {
                "v" => version_ok = v.trim() == "STSv1",
                "id" => id = Some(v.trim().to_owned()),
                _ => {}
            }
        }
        if version_ok {
            if let Some(id) = id {
                return Some(id);
            }
        }
    }
    None
}

/// Cached policies per recipient domain.
pub struct MtaStsCache {
    cache: Mutex<HashMap<String, Arc<StsPolicy>>>,
    resolver: Arc<MxResolver>,
    tls: Arc<ClientConfig>,
    fetch_timeout: Duration,
}

impl MtaStsCache {
    pub fn new(resolver: Arc<MxResolver>, tls: Arc<ClientConfig>) -> Self {
        MtaStsCache {
            cache: Mutex::new(HashMap::new()),
            resolver,
            tls,
            fetch_timeout: Duration::from_secs(30),
        }
    }

    fn cached(&self, domain: &str) -> Option<Arc<StsPolicy>> {
        self.cache
            .lock()
            .ok()
            .and_then(|c| c.get(domain).cloned())
    }

    fn store(&self, domain: &str, policy: Arc<StsPolicy>) {
        if let Ok(mut c) = self.cache.lock() {
            c.insert(domain.to_owned(), policy);
        }
    }

    /// Returns the policy to apply for `domain`, or `None` when it has none.
    pub async fn policy_for(&self, domain: &str) -> Result<Option<Arc<StsPolicy>>, StsError> {
        let domain = domain.trim_end_matches('.').to_lowercase();
        let cached = self.cached(&domain).filter(|p| !p.is_expired());
        let txt = self.resolver.txt(&format!("_mta-sts.{domain}")).await;
        let id = match txt {
            Ok(records) => parse_sts_txt(&records),
            Err(DnsError::NoSuchDomain) | Err(DnsError::NoAddresses) => None,
            Err(e) => {
                // Temporary DNS trouble: keep a valid cached policy, else assume none.
                return match cached {
                    Some(p) => Ok(Some(p)),
                    None => Err(StsError::Dns(e.to_string())),
                };
            }
        };
        let Some(id) = id else {
            // No TXT record: a cached, unexpired policy stays in force (§3.3).
            return Ok(cached);
        };
        if let Some(p) = cached.filter(|p| p.id == id) {
            return Ok(Some(p));
        }
        match self.fetch(&domain, &id).await {
            Ok(policy) => {
                let policy = Arc::new(policy);
                self.store(&domain, policy.clone());
                Ok(Some(policy))
            }
            Err(e) => match self.cached(&domain).filter(|p| !p.is_expired()) {
                Some(p) => {
                    tracing::warn!(domain, error = %e, "mta-sts fetch failed, using cached policy");
                    Ok(Some(p))
                }
                None => Err(e),
            },
        }
    }

    /// Fetches `https://mta-sts.<domain>/.well-known/mta-sts.txt`.
    pub async fn fetch(&self, domain: &str, id: &str) -> Result<StsPolicy, StsError> {
        let host = format!("mta-sts.{domain}");
        let addrs = self
            .resolver
            .resolve_addrs(&host, 443)
            .await
            .map_err(|e| StsError::Fetch(format!("resolve {host}: {e}")))?;
        let body = https_get(
            self.tls.clone(),
            &host,
            &addrs,
            "/.well-known/mta-sts.txt",
            self.fetch_timeout,
        )
        .await
        .map_err(|e| match e {
            HttpError::Status(code) => StsError::Fetch(format!("http {code}")),
            other => StsError::Fetch(other.to_string()),
        })?;
        let text = String::from_utf8(body)
            .map_err(|_| StsError::Invalid("policy is not utf-8".into()))?;
        StsPolicy::parse(&text, id)
    }
}
