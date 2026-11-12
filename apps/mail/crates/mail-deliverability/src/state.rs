//! Shared state for jobs and the HTTP router. Cheap to clone.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::PgPool;

use crate::config::Config;
use crate::dns::Dns;
use crate::error::Result;
use crate::status::Report;

type ReportCache = Arc<Mutex<Option<(Instant, Arc<Report>)>>>;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub cfg: Arc<Config>,
    pub dns: Arc<Dns>,
    pub http: reqwest::Client,
    status_cache: ReportCache,
}

impl AppState {
    pub fn new(pool: PgPool, cfg: Config) -> Result<Self> {
        let dns = Dns::new(&cfg.resolvers)?;
        let http = reqwest::Client::builder()
            .user_agent("scribase-mail-deliverability/0.1")
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            pool,
            cfg: Arc::new(cfg),
            dns: Arc::new(dns),
            http,
            status_cache: Arc::new(Mutex::new(None)),
        })
    }

    pub fn cached_report(&self) -> Option<Arc<Report>> {
        let guard = match self.status_cache.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let ttl = Duration::from_secs(self.cfg.status_cache_secs);
        guard
            .as_ref()
            .filter(|(at, _)| at.elapsed() < ttl)
            .map(|(_, r)| r.clone())
    }

    pub fn cache_report(&self, report: Arc<Report>) {
        let mut guard = match self.status_cache.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = Some((Instant::now(), report));
    }
}
