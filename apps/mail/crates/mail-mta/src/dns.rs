//! MX resolution (RFC 5321 §5.1), null MX (RFC 7505), TLSA lookup (RFC 7672).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use hickory_resolver::config::ResolverOpts;
use hickory_resolver::net::{DnsError as NetDnsError, NetError};
use hickory_resolver::proto::dnssec::Proof;
use hickory_resolver::proto::op::ResponseCode;
use hickory_resolver::proto::rr::rdata::tlsa::{CertUsage, Matching, Selector};
use hickory_resolver::proto::rr::RData;
use hickory_resolver::TokioResolver;

use crate::error::DnsError;

/// One mail exchanger for a domain, in preference order.
#[derive(Debug, Clone)]
pub struct MxHost {
    pub host: String,
    pub preference: u16,
    /// Fixed addresses from a dev override; bypasses A/AAAA lookup.
    pub fixed_addrs: Option<Vec<SocketAddr>>,
}

/// The resolved MX set for a destination domain.
#[derive(Debug, Clone)]
pub struct MxResolution {
    pub hosts: Vec<MxHost>,
    /// True when no MX existed and the domain's own A/AAAA is used (implicit MX).
    pub implicit: bool,
    /// True when every MX record was DNSSEC-validated (needed for DANE).
    pub dnssec_secure: bool,
}

/// A TLSA record for DANE verification.
#[derive(Debug, Clone)]
pub struct TlsaRecord {
    pub usage: CertUsage,
    pub selector: Selector,
    pub matching: Matching,
    pub data: Vec<u8>,
}

/// Wraps hickory with the MTA's resolution rules and dev overrides.
pub struct MxResolver {
    resolver: Arc<TokioResolver>,
    overrides: HashMap<String, Vec<SocketAddr>>,
    dnssec: bool,
}

fn classify(err: NetError) -> DnsError {
    match &err {
        NetError::Dns(NetDnsError::NoRecordsFound(no)) => match no.response_code {
            ResponseCode::NXDomain => DnsError::NoSuchDomain,
            _ => DnsError::NoAddresses,
        },
        NetError::Dns(NetDnsError::ResponseCode(ResponseCode::NXDomain)) => DnsError::NoSuchDomain,
        _ => DnsError::Temporary(err.to_string()),
    }
}

impl MxResolver {
    pub fn new(
        dnssec: bool,
        overrides: HashMap<String, Vec<SocketAddr>>,
    ) -> Result<Self, DnsError> {
        let mut builder = TokioResolver::builder_tokio()
            .map_err(|e| DnsError::Permanent(format!("resolver config: {e}")))?;
        let opts: &mut ResolverOpts = builder.options_mut();
        opts.validate = dnssec;
        opts.attempts = 2;
        let resolver = builder
            .build()
            .map_err(|e| DnsError::Permanent(format!("resolver build: {e}")))?;
        Ok(MxResolver {
            resolver: Arc::new(resolver),
            overrides,
            dnssec,
        })
    }

    pub fn inner(&self) -> &TokioResolver {
        &self.resolver
    }

    /// Resolves the MX set for `domain`, honouring overrides, null MX and implicit MX.
    pub async fn resolve_mx(&self, domain: &str) -> Result<MxResolution, DnsError> {
        let key = domain.trim_end_matches('.').to_lowercase();
        if let Some(addrs) = self.overrides.get(&key) {
            return Ok(MxResolution {
                hosts: vec![MxHost {
                    host: key,
                    preference: 0,
                    fixed_addrs: Some(addrs.clone()),
                }],
                implicit: false,
                dnssec_secure: false,
            });
        }
        let lookup = match self.resolver.mx_lookup(format!("{key}.")).await {
            Ok(l) => l,
            Err(e) => match classify(e) {
                DnsError::NoAddresses => return self.implicit_mx(&key).await,
                other => return Err(other),
            },
        };
        let mut hosts = Vec::new();
        let mut all_secure = true;
        for record in lookup.answers() {
            if let RData::MX(mx) = &record.data {
                all_secure &= record.proof == Proof::Secure;
                let host = mx.exchange.to_utf8().trim_end_matches('.').to_lowercase();
                hosts.push(MxHost {
                    host,
                    preference: mx.preference,
                    fixed_addrs: None,
                });
            }
        }
        if hosts.is_empty() {
            return self.implicit_mx(&key).await;
        }
        if hosts.len() == 1 && hosts[0].host.is_empty() {
            return Err(DnsError::NullMx);
        }
        hosts.retain(|h| !h.is_empty_target());
        hosts.sort_by_key(|h| h.preference);
        Ok(MxResolution {
            hosts,
            implicit: false,
            dnssec_secure: self.dnssec && all_secure,
        })
    }

    async fn implicit_mx(&self, domain: &str) -> Result<MxResolution, DnsError> {
        let addrs = self.resolve_addrs(domain, 25).await?;
        if addrs.is_empty() {
            return Err(DnsError::NoAddresses);
        }
        Ok(MxResolution {
            hosts: vec![MxHost {
                host: domain.to_owned(),
                preference: 0,
                fixed_addrs: Some(addrs),
            }],
            implicit: true,
            dnssec_secure: false,
        })
    }

    /// Resolves A/AAAA for `host`, returning IPv4 first (most MX are reachable on v4).
    pub async fn resolve_addrs(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, DnsError> {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(vec![SocketAddr::new(ip, port)]);
        }
        let name = format!("{}.", host.trim_end_matches('.'));
        let lookup = self.resolver.lookup_ip(name).await.map_err(classify)?;
        let mut v4 = Vec::new();
        let mut v6 = Vec::new();
        for ip in lookup.iter() {
            match ip {
                IpAddr::V4(_) => v4.push(SocketAddr::new(ip, port)),
                IpAddr::V6(_) => v6.push(SocketAddr::new(ip, port)),
            }
        }
        v4.extend(v6);
        if v4.is_empty() {
            return Err(DnsError::NoAddresses);
        }
        Ok(v4)
    }

    /// Looks up `_port._tcp.host` TLSA records. Returns `None` unless the answer
    /// is DNSSEC-secure, because unauthenticated TLSA must be ignored (RFC 7672 §2.2).
    pub async fn tlsa(&self, host: &str, port: u16) -> Option<Vec<TlsaRecord>> {
        if !self.dnssec {
            return None;
        }
        let name = format!("_{port}._tcp.{}.", host.trim_end_matches('.'));
        let lookup = self.resolver.tlsa_lookup(name).await.ok()?;
        let mut records = Vec::new();
        for record in lookup.answers() {
            if record.proof != Proof::Secure {
                return None;
            }
            if let RData::TLSA(t) = &record.data {
                records.push(TlsaRecord {
                    usage: t.cert_usage,
                    selector: t.selector,
                    matching: t.matching,
                    data: t.cert_data.clone(),
                });
            }
        }
        (!records.is_empty()).then_some(records)
    }

    /// Raw TXT lookup joined per record (for `_mta-sts` and `_smtp._tls`).
    pub async fn txt(&self, name: &str) -> Result<Vec<String>, DnsError> {
        let fqdn = format!("{}.", name.trim_end_matches('.'));
        let lookup = self.resolver.txt_lookup(fqdn).await.map_err(classify)?;
        let mut out = Vec::new();
        for record in lookup.answers() {
            if let RData::TXT(txt) = &record.data {
                let joined: Vec<u8> = txt.txt_data.iter().flat_map(|b| b.iter().copied()).collect();
                out.push(String::from_utf8_lossy(&joined).into_owned());
            }
        }
        Ok(out)
    }
}

impl MxHost {
    fn is_empty_target(&self) -> bool {
        self.host.is_empty() || self.host == "."
    }
}

/// Shortens a hickory error for logs.
pub fn describe_net_error(err: &NetDnsError) -> String {
    err.to_string()
}
