//! Shared application state and flow control (per-provider token buckets,
//! circuit breakers, latency windows).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use switchyard_adapters::AdapterMap;
use switchyard_auth::oauth::AuthServer;
use switchyard_auth::{IdentityProvider, KeyVerifier, TokenSigner};
use switchyard_cache::{ResponseCache, SingleFlight};
use switchyard_catalog::Catalog;
use switchyard_core::HttpTransport;
use switchyard_meter::{Caps, MintTransport, RagoTransport};
use switchyard_store::{CredentialRow, Store};
use switchyard_vault::Vault;

use crate::config::Settings;
use crate::pipeline::Shared;
use crate::ratelimit::{SlidingLimiter, REGISTER_GLOBAL, REGISTER_PER_ADDRESS};

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

pub struct Inner {
    pub settings: Settings,
    pub catalog: Arc<Catalog>,
    pub adapters: AdapterMap,
    pub store: Arc<dyn Store>,
    pub keys: Arc<dyn KeyVerifier>,
    pub signer: Arc<TokenSigner>,
    pub oauth: Arc<AuthServer>,
    pub identity: Arc<dyn IdentityProvider>,
    pub vault: Arc<Vault>,
    pub http: Arc<dyn HttpTransport>,
    pub mint: Option<Arc<dyn MintTransport>>,
    pub rago: Option<Arc<dyn RagoTransport>>,
    pub caps: Arc<Caps>,
    pub cache: ResponseCache,
    pub flights: SingleFlight<Shared>,
    /// `(project, Idempotency-Key)` pairs currently executing.
    pub idem_inflight: IdemInflight,
    pub flow: FlowControl,
    /// Picks which stored credential serves a BYO/own-product call when an
    /// org has more than one for the same provider.
    pub cred_pool: CredentialPool,
    /// Caps unauthenticated `POST /oauth/register` per address and overall.
    pub register_limiter: SlidingLimiter,
    pub adapter_config: Arc<BTreeMap<String, String>>,
    pub started: Instant,
}

/// Everything needed to build [`AppState`].
pub struct Deps {
    pub settings: Settings,
    pub catalog: Catalog,
    pub store: Arc<dyn Store>,
    pub keys: Arc<dyn KeyVerifier>,
    pub identity: Arc<dyn IdentityProvider>,
    pub vault: Vault,
    pub http: Arc<dyn HttpTransport>,
    pub mint: Option<Arc<dyn MintTransport>>,
    pub rago: Option<Arc<dyn RagoTransport>>,
    pub signer: TokenSigner,
}

impl AppState {
    pub fn new(d: Deps) -> anyhow::Result<Self> {
        let adapters = switchyard_adapters::build(&d.catalog).map_err(anyhow::Error::msg)?;
        let signer = Arc::new(d.signer);
        let oauth = Arc::new(AuthServer {
            store: d.store.clone(),
            signer: signer.clone(),
            cfg: switchyard_auth::oauth::OAuthConfig::for_issuer(&d.settings.public_url),
            http: Some(d.http.clone()),
        });
        let adapter_config = Arc::new(d.settings.adapter_config.clone());
        let flow = FlowControl::new(&d.catalog);
        Ok(AppState(Arc::new(Inner {
            cache: ResponseCache::new(d.settings.cache_bytes),
            settings: d.settings,
            catalog: Arc::new(d.catalog),
            adapters,
            store: d.store,
            keys: d.keys,
            signer,
            oauth,
            identity: d.identity,
            vault: Arc::new(d.vault),
            http: d.http,
            mint: d.mint,
            rago: d.rago,
            caps: Caps::new(),
            flights: SingleFlight::default(),
            idem_inflight: IdemInflight::default(),
            flow,
            cred_pool: CredentialPool::default(),
            register_limiter: SlidingLimiter::new(REGISTER_PER_ADDRESS, REGISTER_GLOBAL),
            adapter_config,
            started: Instant::now(),
        })))
    }
}

struct Bucket {
    tokens: f64,
    last: Instant,
    rate: f64,
    burst: f64,
}

struct Breaker {
    consecutive_failures: u32,
    open_until: Option<Instant>,
}

pub struct FlowControl {
    buckets: Mutex<HashMap<String, Bucket>>,
    breakers: Mutex<HashMap<String, Breaker>>,
    latencies: Mutex<HashMap<String, VecDeque<u32>>>,
    pub breaker_threshold: u32,
    pub breaker_cooldown: Duration,
}

impl FlowControl {
    pub fn new(catalog: &Catalog) -> Self {
        let mut buckets = HashMap::new();
        for p in catalog.providers() {
            if let Some(rate) = p.rate_per_s {
                let burst = p.burst.unwrap_or(1).max(1) as f64;
                buckets.insert(
                    p.id.clone(),
                    Bucket {
                        tokens: burst,
                        last: Instant::now(),
                        rate,
                        burst,
                    },
                );
            }
        }
        FlowControl {
            buckets: Mutex::new(buckets),
            breakers: Mutex::new(HashMap::new()),
            latencies: Mutex::new(HashMap::new()),
            breaker_threshold: 3,
            breaker_cooldown: Duration::from_secs(60),
        }
    }

    /// Take one token for `provider`, waiting at most `max_wait`. Providers
    /// without a declared rate are unlimited.
    pub async fn acquire(&self, provider: &str, max_wait: Duration) -> bool {
        let deadline = Instant::now() + max_wait;
        loop {
            let wait = {
                let mut b = self.buckets.lock().expect("buckets poisoned");
                let Some(bucket) = b.get_mut(provider) else {
                    return true;
                };
                let now = Instant::now();
                bucket.tokens = (bucket.tokens
                    + now.duration_since(bucket.last).as_secs_f64() * bucket.rate)
                    .min(bucket.burst);
                bucket.last = now;
                if bucket.tokens >= 1.0 {
                    bucket.tokens -= 1.0;
                    return true;
                }
                Duration::from_secs_f64((1.0 - bucket.tokens) / bucket.rate)
            };
            if Instant::now() + wait > deadline {
                return false;
            }
            tokio::time::sleep(wait).await;
        }
    }

    pub fn is_open(&self, provider: &str) -> bool {
        let b = self.breakers.lock().expect("breakers poisoned");
        b.get(provider)
            .and_then(|x| x.open_until)
            .map(|t| t > Instant::now())
            .unwrap_or(false)
    }

    pub fn record(&self, provider: &str, tool: &str, success: bool, latency_ms: u32) {
        {
            let mut b = self.breakers.lock().expect("breakers poisoned");
            let e = b.entry(provider.to_string()).or_insert(Breaker {
                consecutive_failures: 0,
                open_until: None,
            });
            if success {
                e.consecutive_failures = 0;
                e.open_until = None;
            } else {
                e.consecutive_failures += 1;
                if e.consecutive_failures >= self.breaker_threshold {
                    e.open_until = Some(Instant::now() + self.breaker_cooldown);
                    tracing::warn!(provider, "circuit open for {:?}", self.breaker_cooldown);
                }
            }
        }
        let mut l = self.latencies.lock().expect("latency poisoned");
        let w = l.entry(tool.to_string()).or_default();
        if w.len() >= 200 {
            w.pop_front();
        }
        w.push_back(latency_ms);
    }

    /// `(p50, p95)` over the last 200 calls of a tool.
    pub fn percentiles(&self, tool: &str) -> Option<(u32, u32)> {
        let l = self.latencies.lock().expect("latency poisoned");
        let w = l.get(tool)?;
        if w.is_empty() {
            return None;
        }
        let mut v: Vec<u32> = w.iter().copied().collect();
        v.sort_unstable();
        let at = |q: f64| v[((v.len() as f64 - 1.0) * q).round() as usize];
        Some((at(0.5), at(0.95)))
    }
}

/// How long a credential that just failed authentication is skipped by the
/// pool before it is tried again. Mirrors [`FlowControl`]'s breaker cooldown
/// but is keyed per credential row, not per provider: one bad key no longer
/// has to take the whole provider's circuit breaker with it when a sibling
/// key for the same provider is still healthy.
const CREDENTIAL_COOLDOWN: chrono::Duration = chrono::Duration::seconds(120);

/// Picks a credential out of the rows `Store::find_credentials_pool` returns
/// for an (org, provider) pair.
///
/// An org that has stored more than one credential for the same provider
/// (extra BYO keys for throughput, or a spare kept for when the primary is
/// revoked) used to get no benefit from the extras: the lookup always used
/// only the single newest row. This spreads calls round-robin across every
/// row that has not failed in the last [`CREDENTIAL_COOLDOWN`], the same
/// load-balancing shape `maximhq/bifrost` applies across a provider's
/// configured keys (`core/keyselectors/weightedrandom.go`); when every row
/// is in cooldown it still returns the one that failed longest ago rather
/// than refusing the call outright, so a call gets one real shot instead of
/// a guaranteed failure while every key recovers.
#[derive(Default)]
pub struct CredentialPool {
    cursor: Mutex<HashMap<String, usize>>,
}

impl CredentialPool {
    fn healthy(row: &CredentialRow, now: chrono::DateTime<Utc>) -> bool {
        match row.last_error_at {
            None => true,
            Some(at) => now.signed_duration_since(at) >= CREDENTIAL_COOLDOWN,
        }
    }

    /// `rows` must already be every credential for the (org, provider) pair,
    /// in a stable order (oldest first). Returns `None` only when `rows` is
    /// empty.
    pub fn pick<'a>(&self, org_id: &str, provider_id: &str, rows: &'a [CredentialRow]) -> Option<&'a CredentialRow> {
        if rows.len() <= 1 {
            return rows.first();
        }
        let now = Utc::now();
        let healthy: Vec<&CredentialRow> = rows.iter().filter(|r| Self::healthy(r, now)).collect();
        if healthy.is_empty() {
            // Every row is cooling down; give the call one real shot on
            // whichever row failed longest ago instead of refusing outright.
            return rows.iter().min_by_key(|r| r.last_error_at.unwrap_or(chrono::DateTime::<Utc>::MIN_UTC));
        }
        let key = format!("{org_id}\u{1f}{provider_id}");
        let mut cursor = self.cursor.lock().expect("credential pool cursor poisoned");
        let slot = cursor.entry(key).or_insert(0);
        let picked = healthy[*slot % healthy.len()];
        *slot = slot.wrapping_add(1);
        Some(picked)
    }
}

/// In-process claim on an Idempotency-Key while its first request runs, so
/// two concurrent requests with the same key cannot both reach the upstream
/// (e.g. send the same email twice). The stored response covers every later
/// retry; this covers the window before it is written.
#[derive(Default)]
pub struct IdemInflight(std::sync::Mutex<std::collections::HashSet<String>>);

pub struct IdemClaim<'a> {
    set: &'a IdemInflight,
    key: String,
}

impl IdemInflight {
    pub fn claim(&self, project_id: &str, key: &str) -> Option<IdemClaim<'_>> {
        let k = format!("{project_id}\u{1f}{key}");
        let fresh = self
            .0
            .lock()
            .expect("idempotency claims poisoned")
            .insert(k.clone());
        // Build the claim only after the lock is released: its Drop re-locks.
        if fresh {
            Some(IdemClaim { set: self, key: k })
        } else {
            None
        }
    }
}

impl Drop for IdemClaim<'_> {
    fn drop(&mut self) {
        self.set
            .0
            .lock()
            .expect("idempotency claims poisoned")
            .remove(&self.key);
    }
}

#[cfg(test)]
mod credential_pool_tests {
    use super::*;
    use serde_json::json;

    fn row(id: &str, last_error_at: Option<chrono::DateTime<Utc>>) -> CredentialRow {
        CredentialRow {
            id: id.into(),
            org_id: "org_1".into(),
            provider_id: "brave".into(),
            name: id.into(),
            kind: "api_key".into(),
            ciphertext: vec![],
            nonce: vec![],
            meta: json!({}),
            created_at: Utc::now(),
            last_ok_at: None,
            last_error: last_error_at.map(|_| "401".to_string()),
            last_error_at,
        }
    }

    #[test]
    fn single_row_is_always_picked() {
        let pool = CredentialPool::default();
        let rows = vec![row("a", None)];
        assert_eq!(pool.pick("org_1", "brave", &rows).unwrap().id, "a");
    }

    #[test]
    fn empty_pool_picks_nothing() {
        let pool = CredentialPool::default();
        assert!(pool.pick("org_1", "brave", &[]).is_none());
    }

    #[test]
    fn round_robins_across_healthy_rows() {
        let pool = CredentialPool::default();
        let rows = vec![row("a", None), row("b", None), row("c", None)];
        let picks: Vec<String> = (0..6).map(|_| pool.pick("org_1", "brave", &rows).unwrap().id.clone()).collect();
        assert_eq!(picks, vec!["a", "b", "c", "a", "b", "c"], "spreads load evenly, not always the first row");
    }

    #[test]
    fn skips_a_row_that_just_failed() {
        let pool = CredentialPool::default();
        let rows = vec![row("a", Some(Utc::now())), row("b", None)];
        for _ in 0..4 {
            assert_eq!(pool.pick("org_1", "brave", &rows).unwrap().id, "b", "the cooling-down row is never picked while a healthy one exists");
        }
    }

    #[test]
    fn recovers_once_a_failed_row_clears_cooldown() {
        let pool = CredentialPool::default();
        let long_ago = Utc::now() - CREDENTIAL_COOLDOWN - chrono::Duration::seconds(1);
        let rows = vec![row("a", Some(long_ago)), row("b", None)];
        let picks: std::collections::HashSet<String> = (0..10).map(|_| pool.pick("org_1", "brave", &rows).unwrap().id.clone()).collect();
        assert!(picks.contains("a"), "a row is eligible again once its cooldown has elapsed");
    }

    #[test]
    fn every_row_unhealthy_still_returns_the_one_that_failed_longest_ago() {
        let pool = CredentialPool::default();
        let older = Utc::now() - chrono::Duration::seconds(90);
        let newer = Utc::now() - chrono::Duration::seconds(5);
        let rows = vec![row("a", Some(newer)), row("b", Some(older))];
        assert_eq!(pool.pick("org_1", "brave", &rows).unwrap().id, "b", "a call still gets one real shot instead of a guaranteed refusal");
    }

    #[test]
    fn pools_are_isolated_per_org_and_provider() {
        let pool = CredentialPool::default();
        let rows_a = vec![row("x", None), row("y", None)];
        assert_eq!(pool.pick("org_1", "brave", &rows_a).unwrap().id, "x");
        // A different org/provider pair starts its own cursor at zero.
        assert_eq!(pool.pick("org_2", "brave", &rows_a).unwrap().id, "x");
        assert_eq!(pool.pick("org_1", "serp", &rows_a).unwrap().id, "x");
    }
}
