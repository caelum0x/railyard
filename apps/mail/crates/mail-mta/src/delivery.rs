//! Delivery of one message to all recipients at one destination domain:
//! MX walk, TLS policy selection (DANE > MTA-STS > opportunistic),
//! connection reuse, pacing, and result synthesis.

use std::net::SocketAddr;
use std::sync::Arc;

use mail_types::{Envelope, RecipientResult};

use crate::client::{ConnectParams, SmtpConnection};
use crate::config::{MtaConfig, ProviderProfile};
use crate::dns::{MxHost, MxResolution, MxResolver};
use crate::error::{DnsError, SmtpError};
use crate::mta_sts::{MtaStsCache, StsMode, StsPolicy};
use crate::pool::ConnectionPool;
use crate::send::synthetic_result;
use crate::throttle::DomainLimiter;
use crate::tls::{CertPolicy, TlsConfigs};
use crate::tlsrpt::{PolicyInfo, TlsFailure, TlsReportCollector};

/// Everything a domain delivery needs; shared by the transport.
pub(crate) struct Shared {
    pub cfg: MtaConfig,
    pub params: ConnectParams,
    pub resolver: Arc<MxResolver>,
    pub sts: Option<MtaStsCache>,
    pub tls: TlsConfigs,
    pub limiter: DomainLimiter,
    pub pool: ConnectionPool,
    pub tlsrpt: TlsReportCollector,
}

/// TLS requirement derived from policy for a given MX host.
struct TlsPlan {
    policy: CertPolicy,
    required: bool,
    info: PolicyInfo,
}

fn all(rcpts: &[String], code: u16, esc: &str, msg: &str, host: Option<&str>) -> Vec<RecipientResult> {
    rcpts
        .iter()
        .map(|r| synthetic_result(r, code, esc, msg, host))
        .collect()
}

fn failure(result_type: &str, host: Option<&str>, ip: Option<SocketAddr>, reason: Option<String>) -> TlsFailure {
    TlsFailure {
        result_type: result_type.to_owned(),
        sending_mta_ip: None,
        receiving_mx_hostname: host.map(str::to_owned),
        receiving_ip: ip.map(|a| a.ip()),
        failed_session_count: 0,
        failure_reason_code: reason,
    }
}

impl Shared {
    async fn sts_policy(&self, domain: &str) -> Option<Arc<StsPolicy>> {
        if self.cfg.mx_overrides.contains_key(domain) {
            return None;
        }
        let sts = self.sts.as_ref()?;
        match sts.policy_for(domain).await {
            Ok(p) => p,
            Err(e) => {
                self.tlsrpt.record_failure(
                    domain,
                    PolicyInfo::none(domain),
                    failure(e.tlsrpt_result_type(), None, None, Some(e.to_string())),
                );
                None
            }
        }
    }

    async fn plan_for(&self, domain: &str, mx: &MxResolution, host: &MxHost, sts: Option<&StsPolicy>) -> TlsPlan {
        let mx_names: Vec<String> = mx.hosts.iter().map(|h| h.host.clone()).collect();
        if self.cfg.dane_enabled && mx.dnssec_secure {
            if let Some(records) = self.resolver.tlsa(&host.host, 25).await {
                let strings = records
                    .iter()
                    .map(|r| format!("{:?} {:?} {:?} {}", r.usage, r.selector, r.matching, hex(&r.data)))
                    .collect();
                return TlsPlan {
                    policy: CertPolicy::Dane(records),
                    required: true,
                    info: PolicyInfo {
                        policy_type: "tlsa".into(),
                        policy_string: strings,
                        policy_domain: domain.to_owned(),
                        mx_host: vec![host.host.clone()],
                    },
                };
            }
        }
        if let Some(p) = sts.filter(|p| p.mode == StsMode::Enforce) {
            return TlsPlan {
                policy: CertPolicy::WebPki,
                required: true,
                info: PolicyInfo {
                    policy_type: "sts".into(),
                    policy_string: p.raw_lines.clone(),
                    policy_domain: domain.to_owned(),
                    mx_host: mx_names,
                },
            };
        }
        let info = match sts {
            Some(p) => PolicyInfo {
                policy_type: "sts".into(),
                policy_string: p.raw_lines.clone(),
                policy_domain: domain.to_owned(),
                mx_host: mx_names,
            },
            None => PolicyInfo::none(domain),
        };
        TlsPlan {
            policy: CertPolicy::EncryptOnly,
            required: self.cfg.require_tls,
            info,
        }
    }

    /// Connects to `host` at one address, applying the TLS plan.
    async fn connect_host(&self, domain: &str, host: &MxHost, addr: SocketAddr, plan: &TlsPlan) -> Result<SmtpConnection, SmtpError> {
        let mut conn = SmtpConnection::connect(addr, &host.host, &self.params).await?;
        if !conn.caps.starttls {
            if plan.required {
                self.tlsrpt.record_failure(domain, plan.info.clone(), failure("starttls-not-supported", Some(&host.host), Some(addr), None));
                conn.quit().await;
                return Err(SmtpError::TlsRequired);
            }
            tracing::info!(domain, host = %host.host, "no STARTTLS offered; continuing in cleartext");
            return Ok(conn);
        }
        let tls_cfg = self.tls.for_policy(&plan.policy).map_err(|e| SmtpError::Tls(e.to_string()))?;
        match conn.starttls(tls_cfg, &host.host).await {
            Ok(()) => {
                self.tlsrpt.record_success(domain, plan.info.clone());
                Ok(conn)
            }
            Err(e) => {
                let result_type = match &plan.policy {
                    CertPolicy::Dane(_) => "dane-required",
                    CertPolicy::WebPki => "certificate-not-trusted",
                    CertPolicy::EncryptOnly => "validation-failure",
                };
                self.tlsrpt.record_failure(domain, plan.info.clone(), failure(result_type, Some(&host.host), Some(addr), Some(e.to_string())));
                if plan.required {
                    return Err(e);
                }
                tracing::warn!(domain, host = %host.host, error = %e, "STARTTLS failed; retrying in cleartext (opportunistic)");
                SmtpConnection::connect(addr, &host.host, &self.params).await
            }
        }
    }

    /// Walks MX hosts in preference order until one session is established.
    async fn connect_any(&self, domain: &str, mx: &MxResolution, sts: Option<&StsPolicy>) -> Result<SmtpConnection, SmtpError> {
        let mut last = SmtpError::Protocol("no mail exchangers to try".into());
        for host in &mx.hosts {
            if let Some(p) = sts.filter(|p| p.mode == StsMode::Enforce) {
                if !p.mx_matches(&host.host) {
                    tracing::warn!(domain, host = %host.host, "MX not in MTA-STS policy; skipping");
                    self.tlsrpt.record_failure(domain, PolicyInfo { policy_type: "sts".into(), policy_string: p.raw_lines.clone(), policy_domain: domain.to_owned(), mx_host: vec![host.host.clone()] }, failure("validation-failure", Some(&host.host), None, Some("mx host does not match policy".into())));
                    last = SmtpError::Protocol(format!("MX {} rejected by MTA-STS policy", host.host));
                    continue;
                }
            }
            let addrs = match &host.fixed_addrs {
                Some(a) => a.clone(),
                None => match self.resolver.resolve_addrs(&host.host, 25).await {
                    Ok(a) => a,
                    Err(e) => {
                        last = SmtpError::Protocol(format!("{}: {e}", host.host));
                        continue;
                    }
                },
            };
            let plan = self.plan_for(domain, mx, host, sts).await;
            for addr in addrs {
                match self.connect_host(domain, host, addr, &plan).await {
                    Ok(conn) => return Ok(conn),
                    Err(e) => {
                        tracing::warn!(domain, host = %host.host, %addr, error = %e, "connection attempt failed");
                        last = e;
                    }
                }
            }
        }
        Err(last)
    }

    fn results_for_error(&self, rcpts: &[String], err: &SmtpError, host: Option<&str>) -> Vec<RecipientResult> {
        match err {
            SmtpError::Reply { reply, .. } => rcpts
                .iter()
                .map(|r| RecipientResult {
                    rcpt: r.clone(),
                    code: reply.code,
                    enhanced: reply.enhanced.clone(),
                    message: reply.message(),
                    outcome: reply.outcome(),
                    remote_host: host.map(str::to_owned),
                })
                .collect(),
            SmtpError::TooLarge { size, limit } => all(rcpts, 552, "5.3.4", &format!("message size {size} exceeds server limit {limit}"), host),
            SmtpError::Utf8Unsupported => all(rcpts, 553, "5.6.7", "server does not support SMTPUTF8 addresses", host),
            SmtpError::TlsRequired => all(rcpts, 451, "4.7.5", "TLS required by policy but not available", host),
            SmtpError::Tls(m) => all(rcpts, 451, "4.7.5", &format!("TLS failure: {m}"), host),
            SmtpError::Timeout(phase) => all(rcpts, 451, "4.4.2", &format!("timeout during {phase}"), host),
            SmtpError::Io { phase, source } => all(rcpts, 451, "4.4.2", &format!("i/o error during {phase}: {source}"), host),
            SmtpError::Protocol(m) => all(rcpts, 451, "4.4.1", m, host),
        }
    }

    /// Delivers to every recipient of one domain.
    pub(crate) async fn deliver_domain(self: Arc<Self>, domain: String, mail_from: String, rcpts: Vec<String>, raw: Arc<Vec<u8>>) -> Vec<RecipientResult> {
        let mx = match self.resolver.resolve_mx(&domain).await {
            Ok(mx) => mx,
            Err(DnsError::NullMx) => return all(&rcpts, 556, "5.1.10", "domain does not accept mail (null MX)", None),
            Err(DnsError::NoSuchDomain) => return all(&rcpts, 550, "5.1.2", "recipient domain does not exist", None),
            Err(DnsError::NoAddresses) => return all(&rcpts, 550, "5.1.2", "no mail exchanger has an address", None),
            Err(e) => return all(&rcpts, 451, "4.4.3", &format!("dns failure: {e}"), None),
        };
        let mx_names: Vec<String> = mx.hosts.iter().map(|h| h.host.clone()).collect();
        let profile: ProviderProfile = self.cfg.profile_for(&domain, &mx_names).clone();
        let sts = self.sts_policy(&domain).await;

        let allowed = self.limiter.hourly_allowance(&domain, &profile, rcpts.len());
        let (rcpts, over_cap) = rcpts.split_at(allowed);
        let mut results = all(over_cap, 451, "4.7.1", &format!("hourly cap for {domain} reached ({} profile)", profile.name), None);
        if rcpts.is_empty() {
            return results;
        }

        let _permit = self.limiter.acquire(&domain, &profile).await;
        let mut conn = self.pool.take(&domain, profile.max_messages_per_connection);
        for chunk in rcpts.chunks(profile.max_recipients_per_message.max(1)) {
            if conn.is_none() {
                match self.connect_any(&domain, &mx, sts.as_deref()).await {
                    Ok(c) => conn = Some(c),
                    Err(e) => {
                        results.extend(self.results_for_error(chunk, &e, None));
                        continue;
                    }
                }
            }
            let Some(active) = conn.as_mut() else { continue };
            self.limiter.pace(&domain, &profile).await;
            let envelope = Envelope {
                mail_from: mail_from.clone(),
                rcpt_to: chunk.to_vec(),
            };
            match active.send(&envelope, &raw).await {
                Ok(r) => {
                    self.limiter.note_sent(&domain, &profile, chunk.len());
                    results.extend(r);
                }
                Err(e) => {
                    let host = active.remote_host.clone();
                    results.extend(self.results_for_error(chunk, &e, Some(&host)));
                    if e.is_connection_level() {
                        if let Some(c) = conn.take() {
                            c.quit().await;
                        }
                    }
                }
            }
        }
        if let Some(c) = conn {
            self.pool.put(&domain, c, profile.max_messages_per_connection, profile.max_connections);
        }
        results
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
