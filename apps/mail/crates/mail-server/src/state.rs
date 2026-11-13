//! Shared application state: store, config, signing secret, the per-caller
//! rate limiter, the session-JWT verifier and the system sender used for
//! invitation emails. Cheap to clone.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mail_core::{CoreConfig, PgStore, SigningSecret};
use mail_mta::RelayPool;
use uuid::Uuid;

use crate::billing::dodo::Dodo;
use crate::jwt::JwtVerifier;
use crate::oci::Oci;

#[derive(Clone)]
pub struct AppState {
    pub store: PgStore,
    pub cfg: Arc<CoreConfig>,
    pub secret: SigningSecret,
    pub limiter: RateLimiter,
    /// `None` disables session (dashboard) login; API keys still work.
    pub jwt: Option<Arc<JwtVerifier>>,
    /// `From` for invitation emails, on a domain of the system account.
    pub system_from: Option<String>,
    pub invite_ttl: Duration,
    /// OCI Email Delivery onboarding (`OCI_ONBOARDING=on`); `None` means
    /// domains get only our own DKIM/SPF/DMARC records.
    pub oci: Option<Arc<Oci>>,
    /// The relay pool when `MAIL_TRANSPORT=relay-pool`, for `/healthz`.
    pub relay_pool: Option<Arc<RelayPool>>,
    /// Dodo Payments client (`DODO_API_KEY`); `None` = billing endpoints
    /// answer 503 and usage is only recorded locally.
    pub dodo: Option<Arc<Dodo>>,
    /// Operator key for `/admin/*` (`ADMIN_API_KEY`); `None` disables them.
    pub admin_key: Option<Arc<String>>,
    /// Trust `X-Forwarded-For` / `X-Real-IP` for client IPs (`TRUST_PROXY`).
    pub trust_proxy: bool,
    /// Extra disposable email domains (`DISPOSABLE_DOMAINS_FILE`).
    pub extra_disposable: Arc<Vec<String>>,
}

/// In-memory token bucket per caller id (API key id, or account / user id
/// for session callers).
#[derive(Clone)]
pub struct RateLimiter {
    per_second: f64,
    buckets: Arc<Mutex<HashMap<Uuid, Bucket>>>,
}

#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    refilled: Instant,
}

impl RateLimiter {
    pub fn new(per_second: f64) -> Self {
        Self {
            per_second: per_second.max(0.1),
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns `true` when the call is allowed.
    pub fn allow(&self, key: Uuid) -> bool {
        let now = Instant::now();
        let mut buckets = match self.buckets.lock() {
            Ok(b) => b,
            Err(poisoned) => poisoned.into_inner(),
        };
        let bucket = buckets.entry(key).or_insert(Bucket {
            tokens: self.per_second,
            refilled: now,
        });
        let elapsed = now.duration_since(bucket.refilled).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.per_second).min(self.per_second);
        bucket.refilled = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}
