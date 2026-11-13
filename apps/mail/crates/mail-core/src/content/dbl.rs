//! Spamhaus DBL (or any DBL-style zone) lookups for link hosts, cached.
//! `<host>.<zone>` resolving to 127.0.1.x means listed; 127.255.255.x means
//! the resolver was refused (public resolvers are), which we treat as unknown.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use hickory_resolver::proto::rr::RData;
use hickory_resolver::{Resolver, TokioResolver};

use super::urls::{is_ip_literal, registrable};

const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_MAX: usize = 20_000;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);

/// Result of a DBL query for one host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    Listed(Ipv4Addr),
    Clean,
    /// Resolver refused / network error: never blocks a send.
    Unknown,
}

pub struct DblChecker {
    zone: String,
    resolver: TokioResolver,
    cache: Mutex<HashMap<String, (Instant, Listing)>>,
}

static GLOBAL: OnceLock<Option<DblChecker>> = OnceLock::new();

impl DblChecker {
    /// Build a checker for `zone` (e.g. `dbl.spamhaus.org`, or
    /// `<key>.dbl.dq.spamhaus.net` with a DQS key).
    pub fn new(zone: &str) -> Option<Self> {
        let resolver = Resolver::builder_tokio()
            .and_then(|b| b.build())
            .map_err(|e| tracing::warn!(error = %e, "DBL checker: no system resolver; URL blocklist disabled"))
            .ok()?;
        Some(Self {
            zone: zone.trim_end_matches('.').to_string(),
            resolver,
            cache: Mutex::new(HashMap::new()),
        })
    }

    /// Process-wide checker, created on first use. `None` when `zone` is
    /// empty/`off`.
    pub fn global(zone: Option<&str>) -> Option<&'static DblChecker> {
        GLOBAL
            .get_or_init(|| match zone {
                Some(z) if !z.is_empty() && !z.eq_ignore_ascii_case("off") => DblChecker::new(z),
                _ => None,
            })
            .as_ref()
    }

    fn cached(&self, key: &str) -> Option<Listing> {
        let cache = self.cache.lock().ok()?;
        cache
            .get(key)
            .filter(|(at, _)| at.elapsed() < CACHE_TTL)
            .map(|(_, l)| *l)
    }

    fn remember(&self, key: String, listing: Listing) {
        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= CACHE_MAX {
                cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
                if cache.len() >= CACHE_MAX {
                    cache.clear();
                }
            }
            cache.insert(key, (Instant::now(), listing));
        }
    }

    /// Look one host up (registrable domain; IP literals are skipped).
    pub async fn lookup(&self, host: &str) -> Listing {
        if is_ip_literal(host) {
            return Listing::Clean;
        }
        let domain = registrable(host);
        if let Some(hit) = self.cached(&domain) {
            return hit;
        }
        let qname = format!("{domain}.{}.", self.zone);
        let listing =
            match tokio::time::timeout(LOOKUP_TIMEOUT, self.resolver.ipv4_lookup(&qname)).await {
                Ok(Ok(answers)) => answers
                    .answers()
                    .iter()
                    .filter_map(|r| match &r.data {
                        RData::A(a) => Some(a.0),
                        _ => None,
                    })
                    .find(|ip| ip.octets()[0] == 127)
                    .map(|ip| match ip.octets() {
                        [127, 255, 255, _] => Listing::Unknown,
                        [127, 0, 1, _] | [127, 0, 2, _] => Listing::Listed(ip),
                        _ => Listing::Clean,
                    })
                    .unwrap_or(Listing::Clean),
                Ok(Err(e)) if e.is_no_records_found() => Listing::Clean,
                Ok(Err(e)) => {
                    tracing::debug!(host = %domain, error = %e, "DBL lookup failed");
                    Listing::Unknown
                }
                Err(_) => Listing::Unknown,
            };
        self.remember(domain, listing);
        listing
    }

    /// First listed host among `hosts`, if any.
    pub async fn first_listed(&self, hosts: &[String]) -> Option<(String, Ipv4Addr)> {
        for host in hosts.iter().take(50) {
            if let Listing::Listed(code) = self.lookup(host).await {
                return Some((host.clone(), code));
            }
        }
        None
    }

    pub fn zone(&self) -> &str {
        &self.zone
    }
}
