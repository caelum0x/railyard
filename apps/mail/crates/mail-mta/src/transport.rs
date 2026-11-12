//! `DirectTransport`: the `mail_types::Transport` implementation that
//! delivers straight to recipient MX hosts.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use mail_types::{DeliveryOutcome, Envelope, RecipientResult, Transport};
use tokio::task::JoinSet;

use crate::client::ConnectParams;
use crate::config::MtaConfig;
use crate::delivery::Shared;
use crate::dns::MxResolver;
use crate::error::MtaError;
use crate::mta_sts::MtaStsCache;
use crate::pool::ConnectionPool;
use crate::send::synthetic_result;
use crate::throttle::DomainLimiter;
use crate::tls::{CertPolicy, TlsConfigs};
use crate::tlsrpt::TlsReportCollector;
use crate::warmup::{WarmupDecision, WarmupScheduler};

/// Direct-to-MX outbound transport.
pub struct DirectTransport {
    shared: Arc<Shared>,
    warmup: Option<Arc<WarmupScheduler>>,
}

impl DirectTransport {
    /// Builds every component from `cfg`. Connects to Postgres only when
    /// warm-up is enabled or a `DATABASE_URL` is given for TLS-RPT persistence.
    pub async fn new(cfg: MtaConfig) -> Result<Self, MtaError> {
        let resolver = Arc::new(
            MxResolver::new(cfg.dnssec_validate, cfg.mx_overrides.clone())
                .map_err(|e| MtaError::Resolver(e.to_string()))?,
        );
        let tls = TlsConfigs::new()?;
        let sts = if cfg.mta_sts_enabled {
            let https = tls.for_policy(&CertPolicy::WebPki)?;
            Some(MtaStsCache::new(resolver.clone(), https))
        } else {
            None
        };
        let warmup = match (&cfg.database_url, cfg.warmup_enabled, cfg.source_ip) {
            (Some(url), true, Some(ip)) => Some(Arc::new(
                WarmupScheduler::connect(url, &ip.to_string(), cfg.warmup_schedule.clone()).await?,
            )),
            (Some(_), true, None) => {
                return Err(MtaError::Config("MTA_WARMUP=1 requires MTA_SOURCE_IP".into()));
            }
            (None, true, _) => {
                return Err(MtaError::Config("MTA_WARMUP=1 requires DATABASE_URL".into()));
            }
            _ => None,
        };
        let db = warmup.as_ref().map(|w| w.pool().clone());
        let tlsrpt = TlsReportCollector::new(
            cfg.tlsrpt_org_name.clone(),
            cfg.tlsrpt_contact.clone(),
            cfg.source_ip,
            db,
        );
        let params = ConnectParams {
            ehlo_hostname: cfg.ehlo_hostname.clone(),
            source_ip: cfg.source_ip,
            timeouts: cfg.timeouts.clone(),
        };
        let shared = Shared {
            pool: ConnectionPool::new(cfg.idle_connection_ttl),
            params,
            cfg,
            resolver,
            sts,
            tls,
            limiter: DomainLimiter::default(),
            tlsrpt,
        };
        Ok(DirectTransport {
            shared: Arc::new(shared),
            warmup,
        })
    }

    pub async fn from_env() -> Result<Self, MtaError> {
        Self::new(MtaConfig::from_env()?).await
    }

    pub fn config(&self) -> &MtaConfig {
        &self.shared.cfg
    }

    pub fn resolver(&self) -> &MxResolver {
        &self.shared.resolver
    }

    pub fn mta_sts(&self) -> Option<&MtaStsCache> {
        self.shared.sts.as_ref()
    }

    pub fn tls_reports(&self) -> &TlsReportCollector {
        &self.shared.tlsrpt
    }

    pub fn warmup(&self) -> Option<&WarmupScheduler> {
        self.warmup.as_deref()
    }

    /// Closes idle pooled connections.
    pub fn shutdown(&self) {
        self.shared.pool.drain();
    }

    /// Groups recipients by lower-cased domain; malformed ones bounce at once.
    fn group(&self, envelope: &Envelope) -> (BTreeMap<String, Vec<String>>, Vec<RecipientResult>) {
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut rejected = Vec::new();
        for rcpt in &envelope.rcpt_to {
            match rcpt.rsplit_once('@') {
                Some((local, domain)) if !local.is_empty() && !domain.is_empty() && !domain.contains(['<', '>', ' ']) => {
                    groups
                        .entry(domain.trim_end_matches('.').to_lowercase())
                        .or_default()
                        .push(rcpt.clone());
                }
                _ => rejected.push(synthetic_result(rcpt, 553, "5.1.3", "malformed recipient address", None)),
            }
        }
        (groups, rejected)
    }
}

#[async_trait]
impl Transport for DirectTransport {
    async fn deliver(&self, envelope: &Envelope, raw: &[u8]) -> Vec<RecipientResult> {
        let cfg = &self.shared.cfg;
        if raw.len() > cfg.max_message_size {
            return envelope
                .rcpt_to
                .iter()
                .map(|r| synthetic_result(r, 552, "5.3.4", "message exceeds configured maximum size", None))
                .collect();
        }
        let (groups, mut results) = self.group(envelope);
        let total: u32 = groups.values().map(|v| v.len() as u32).sum();
        if total == 0 {
            return results;
        }
        if let Some(warmup) = &self.warmup {
            match warmup.try_reserve(total).await {
                Ok(WarmupDecision::Allowed { .. }) => {}
                Ok(WarmupDecision::Denied { day_index, cap, sent }) => {
                    let msg = format!("warm-up cap reached (day {day_index}: {sent}/{cap} sent); retry tomorrow");
                    for rcpts in groups.values() {
                        results.extend(rcpts.iter().map(|r| synthetic_result(r, 451, "4.7.1", &msg, None)));
                    }
                    return results;
                }
                Err(e) => {
                    tracing::error!(error = %e, "warm-up store unavailable; deferring");
                    for rcpts in groups.values() {
                        results.extend(rcpts.iter().map(|r| synthetic_result(r, 451, "4.3.0", "warm-up store unavailable", None)));
                    }
                    return results;
                }
            }
        }
        let raw = Arc::new(raw.to_vec());
        let mut set = JoinSet::new();
        for (domain, rcpts) in groups {
            let shared = self.shared.clone();
            let mail_from = envelope.mail_from.clone();
            let raw = raw.clone();
            set.spawn(shared.deliver_domain(domain, mail_from, rcpts, raw));
        }
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(r) => results.extend(r),
                Err(e) => tracing::error!(error = %e, "domain delivery task panicked"),
            }
        }
        if let Some(warmup) = &self.warmup {
            let count = |o: DeliveryOutcome| results.iter().filter(|r| r.outcome == o).count() as u32;
            if let Err(e) = warmup
                .record_outcome(count(DeliveryOutcome::Delivered), count(DeliveryOutcome::Deferred), count(DeliveryOutcome::Bounced))
                .await
            {
                tracing::error!(error = %e, "could not record warm-up outcome");
            }
        }
        results
    }
}
