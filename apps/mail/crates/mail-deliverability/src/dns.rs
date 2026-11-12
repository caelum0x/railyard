//! Thin wrapper over hickory: a configurable resolver with lookups that
//! distinguish "no such record" (Ok(empty)) from resolver failures (Err).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use hickory_resolver::config::{NameServerConfig, ResolverConfig};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::proto::rr::RData;
use hickory_resolver::{Resolver, TokioResolver};

use crate::error::{DlvError, Result};

pub struct Dns {
    resolver: TokioResolver,
    /// Human-readable description for logs and the status page.
    pub description: String,
}

impl Dns {
    pub fn new(servers: &[SocketAddr]) -> Result<Self> {
        let provider = TokioRuntimeProvider::new();
        let (mut builder, description) = if servers.is_empty() {
            let b = Resolver::builder(provider)
                .map_err(|e| DlvError::Dns(format!("system resolver config: {e}")))?;
            (b, "system resolver".to_string())
        } else {
            let name_servers = servers
                .iter()
                .map(|sa| {
                    let mut ns = NameServerConfig::udp_and_tcp(sa.ip());
                    for conn in &mut ns.connections {
                        conn.port = sa.port();
                    }
                    ns
                })
                .collect();
            let cfg = ResolverConfig::from_name_servers(name_servers);
            let desc = servers.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(", ");
            (Resolver::builder_with_config(cfg, provider), desc)
        };
        {
            let opts = builder.options_mut();
            opts.timeout = Duration::from_secs(5);
            opts.attempts = 2;
        }
        let resolver = builder
            .build()
            .map_err(|e| DlvError::Dns(format!("resolver build: {e}")))?;
        Ok(Self {
            resolver,
            description,
        })
    }

    /// TXT strings (each record's chunks concatenated). Empty when absent.
    pub async fn txt(&self, name: &str) -> Result<Vec<String>> {
        match self.resolver.txt_lookup(fqdn(name)).await {
            Ok(lookup) => Ok(lookup
                .answers()
                .iter()
                .filter_map(|r| match &r.data {
                    RData::TXT(txt) => Some(
                        txt.txt_data
                            .iter()
                            .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
                            .collect::<String>(),
                    ),
                    _ => None,
                })
                .collect()),
            Err(e) if e.is_no_records_found() => Ok(Vec::new()),
            Err(e) => Err(DlvError::Dns(format!("TXT {name}: {e}"))),
        }
    }

    /// A records. Empty when NXDOMAIN / no data.
    pub async fn a(&self, name: &str) -> Result<Vec<Ipv4Addr>> {
        match self.resolver.ipv4_lookup(fqdn(name)).await {
            Ok(lookup) => Ok(lookup
                .answers()
                .iter()
                .filter_map(|r| match &r.data {
                    RData::A(a) => Some(a.0),
                    _ => None,
                })
                .collect()),
            Err(e) if e.is_no_records_found() => Ok(Vec::new()),
            Err(e) => Err(DlvError::Dns(format!("A {name}: {e}"))),
        }
    }

    /// All addresses (A + AAAA) for a hostname.
    pub async fn addrs(&self, name: &str) -> Result<Vec<IpAddr>> {
        let mut out: Vec<IpAddr> = self.a(name).await?.into_iter().map(IpAddr::V4).collect();
        match self.resolver.ipv6_lookup(fqdn(name)).await {
            Ok(lookup) => out.extend(lookup.answers().iter().filter_map(|r| match &r.data {
                RData::AAAA(a) => Some(IpAddr::V6(a.0)),
                _ => None,
            })),
            Err(e) if e.is_no_records_found() => {}
            Err(e) => return Err(DlvError::Dns(format!("AAAA {name}: {e}"))),
        }
        Ok(out)
    }

    /// PTR names for an address (no trailing dot). Empty when none.
    pub async fn ptr(&self, ip: IpAddr) -> Result<Vec<String>> {
        let name = reverse_name(ip);
        match self.resolver.reverse_lookup(name.as_str()).await {
            Ok(lookup) => Ok(lookup
                .answers()
                .iter()
                .filter_map(|r| match &r.data {
                    RData::PTR(p) => Some(p.0.to_utf8().trim_end_matches('.').to_string()),
                    _ => None,
                })
                .collect()),
            Err(e) if e.is_no_records_found() => Ok(Vec::new()),
            Err(e) => Err(DlvError::Dns(format!("PTR {ip}: {e}"))),
        }
    }
}

fn fqdn(name: &str) -> String {
    if name.ends_with('.') {
        name.to_string()
    } else {
        format!("{name}.")
    }
}

/// `in-addr.arpa` / `ip6.arpa` name for an address.
pub fn reverse_name(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            format!("{}.{}.{}.{}.in-addr.arpa.", o[3], o[2], o[1], o[0])
        }
        IpAddr::V6(v6) => {
            let nibbles: Vec<String> = v6
                .octets()
                .iter()
                .rev()
                .flat_map(|b| [format!("{:x}", b & 0x0f), format!("{:x}", b >> 4)])
                .collect();
            format!("{}.ip6.arpa.", nibbles.join("."))
        }
    }
}

/// Reversed-octet label used by DNSBL zones, e.g. `2.0.0.127` for 127.0.0.2.
pub fn dnsbl_label(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            format!("{}.{}.{}.{}", o[3], o[2], o[1], o[0])
        }
        IpAddr::V6(v6) => v6
            .octets()
            .iter()
            .rev()
            .flat_map(|b| [format!("{:x}", b & 0x0f), format!("{:x}", b >> 4)])
            .collect::<Vec<_>>()
            .join("."),
    }
}
