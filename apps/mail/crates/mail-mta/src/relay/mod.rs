//! `RelayPool`: `mail_types::Transport` over N authenticated SMTP relays with
//! health-checked failover and per-relay daily quotas.
//!
//! Order of relays is priority order (primary = OCI Email Delivery). For
//! each message the pool walks the relays that are healthy and under quota;
//! it moves to the next relay on connect/TLS/AUTH failure, on 4xx from the
//! relay at MAIL FROM/DATA, or when the relay refuses the message outright
//! (so a sender unapproved on OCI can still go out through a relay that
//! owns the domain). It never fails over on a recipient-level reply, nor
//! after the final `.` was sent (duplicate risk).

pub mod classify;
pub mod config;
pub mod endpoint;
pub mod state;
pub mod transaction;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use mail_types::{Envelope, RecipientResult, Transport};

pub use classify::{is_relay_rejection, RejectKind, RelayFailure, RELAY_REJECTED_PREFIX};
pub use config::{RelayConfig, RelayPoolConfig, RelayTls};
pub use endpoint::Relay;
pub use state::RelayHealth;
pub use transaction::RelayAttempt;

use crate::client::ConnectParams;
use crate::error::MtaError;
use crate::tls::TlsConfigs;

pub struct RelayPool {
    relays: Vec<Arc<Relay>>,
    cfg: RelayPoolConfig,
}

impl RelayPool {
    pub fn new(cfg: RelayPoolConfig) -> Result<Self, MtaError> {
        if cfg.relays.is_empty() {
            return Err(MtaError::Config("relay pool needs at least one relay".into()));
        }
        let tls = Arc::new(TlsConfigs::new()?);
        let params = ConnectParams {
            ehlo_hostname: cfg.ehlo_hostname.clone(),
            source_ip: None,
            timeouts: cfg.timeouts.clone(),
        };
        let relays = cfg
            .relays
            .iter()
            .cloned()
            .map(|r| Arc::new(Relay::new(r, params.clone(), tls.clone(), cfg.dev_trust_any_cert)))
            .collect();
        for r in &cfg.relays {
            tracing::info!(relay = %r, quota = ?r.daily_quota, auth = r.username.is_some(), "relay configured");
        }
        Ok(RelayPool { relays, cfg })
    }

    pub fn from_env() -> Result<Self, MtaError> {
        Self::new(RelayPoolConfig::from_env()?)
    }

    pub fn relays(&self) -> &[Arc<Relay>] {
        &self.relays
    }

    /// Current health of every relay, in priority order.
    pub fn health(&self) -> Vec<RelayHealth> {
        self.relays.iter().map(|r| r.health()).collect()
    }

    /// Probes every relay once (start-up check). Returns how many are up.
    pub async fn probe_all(&self) -> usize {
        let mut up = 0;
        for r in &self.relays {
            if r.probe(self.cfg.failure_backoff, self.cfg.max_backoff).await {
                up += 1;
            }
        }
        up
    }

    /// Background loop: re-probes relays that are in back-off so they come
    /// back as soon as they work, and every relay on the configured interval.
    pub fn spawn_health_checks(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let pool = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            let mut since_full = Duration::ZERO;
            loop {
                tick.tick().await;
                since_full += Duration::from_secs(5);
                let full = since_full >= pool.cfg.health_interval;
                if full {
                    since_full = Duration::ZERO;
                }
                for r in &pool.relays {
                    if full || (r.state.is_unhealthy() && r.state.is_available()) {
                        r.probe(pool.cfg.failure_backoff, pool.cfg.max_backoff).await;
                    }
                }
            }
        })
    }
}

#[async_trait]
impl Transport for RelayPool {
    async fn deliver(&self, envelope: &Envelope, raw: &[u8]) -> Vec<RecipientResult> {
        let n = envelope.rcpt_to.len() as u64;
        let mut skipped: Vec<String> = Vec::new();
        let mut rejection: Option<Vec<RecipientResult>> = None;
        for relay in &self.relays {
            let name = relay.name();
            if !relay.state.is_available() {
                skipped.push(format!("{name}: in back-off"));
                continue;
            }
            if !relay.state.reserve(n, relay.cfg.daily_quota) {
                tracing::warn!(relay = name, quota = ?relay.cfg.daily_quota, "relay daily quota exhausted; trying next");
                skipped.push(format!("{name}: daily quota exhausted"));
                continue;
            }
            match relay.attempt(envelope, raw).await {
                RelayAttempt::Done(results) => {
                    relay.state.mark_success();
                    let ok = results.iter().filter(|r| r.code / 100 == 2).count();
                    tracing::info!(relay = name, recipients = results.len(), accepted = ok, "relay accepted transaction");
                    return results;
                }
                RelayAttempt::Ambiguous(results) => {
                    tracing::error!(relay = name, "connection lost after end-of-data; deferring without failover");
                    return results;
                }
                RelayAttempt::Rejected(results) => {
                    relay.state.release(n);
                    relay.state.mark_success();
                    let why = results.first().map(|r| r.message.clone()).unwrap_or_default();
                    tracing::error!(relay = name, %why, "relay rejected the message; trying next relay");
                    skipped.push(format!("{name}: {why}"));
                    rejection.get_or_insert(results);
                }
                RelayAttempt::Failed(failure) => {
                    relay.state.release(n);
                    if let RelayFailure::QuotaExhausted(_) = &failure {
                        relay.state.mark_quota_exhausted(Duration::from_secs(3600));
                    }
                    let wait = relay.state.mark_failure(failure.message().to_owned(), self.cfg.failure_backoff, self.cfg.max_backoff);
                    tracing::warn!(relay = name, error = failure.message(), backoff_secs = wait.as_secs(), "relay failed; failing over");
                    skipped.push(format!("{name}: {}", failure.message()));
                }
            }
        }
        if let Some(results) = rejection {
            return results;
        }
        classify::unavailable_results(&envelope.rcpt_to, &skipped.join("; "))
    }
}
