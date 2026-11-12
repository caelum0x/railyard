//! DNS blocklist checks: reversed-IP (and domain) lookups against Spamhaus
//! ZEN/DBL, Barracuda, SpamCop, SORBS, UCEPROTECT L1, PSBL and URIBL.
//!
//! Spamhaus answers `127.255.255.252/254/255` when the query is malformed,
//! came through a public/open resolver, or exceeded the free quota. Those are
//! `refused`, never `listed`. Any answer outside 127.0.0.0/8 is `unknown`
//! (likely a hijacking resolver), also never `listed`.

use std::net::{IpAddr, Ipv4Addr};

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::dns::{dnsbl_label, Dns};
use crate::error::Result;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    Ip,
    Domain,
}

impl TargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ip => "ip",
            Self::Domain => "domain",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListDef {
    pub name: String,
    pub zone: String,
    pub kind: TargetKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VerdictKind {
    Listed,
    Clean,
    Refused,
    Unknown,
}

impl VerdictKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Listed => "listed",
            Self::Clean => "clean",
            Self::Refused => "refused",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Verdict {
    pub kind: VerdictKind,
    pub codes: Vec<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlocklistResult {
    pub target: String,
    pub target_kind: TargetKind,
    pub list: String,
    pub zone: String,
    pub verdict: Verdict,
}

/// Built-in lists. A Spamhaus DQS key switches ZEN/DBL to the keyed zones,
/// which also answer through public resolvers.
pub fn default_lists(dqs_key: Option<&str>) -> Vec<ListDef> {
    let (zen, dbl) = match dqs_key {
        Some(k) => (format!("{k}.zen.dq.spamhaus.net"), format!("{k}.dbl.dq.spamhaus.net")),
        None => ("zen.spamhaus.org".into(), "dbl.spamhaus.org".into()),
    };
    let def = |name: &str, zone: String, kind| ListDef {
        name: name.to_string(),
        zone,
        kind,
    };
    vec![
        def("Spamhaus ZEN", zen, TargetKind::Ip),
        def("Barracuda", "b.barracudacentral.org".into(), TargetKind::Ip),
        def("SpamCop", "bl.spamcop.net".into(), TargetKind::Ip),
        def("SORBS", "dnsbl.sorbs.net".into(), TargetKind::Ip),
        def("UCEPROTECT L1", "dnsbl-1.uceprotect.net".into(), TargetKind::Ip),
        def("PSBL", "psbl.surriel.com".into(), TargetKind::Ip),
        def("Spamhaus DBL", dbl, TargetKind::Domain),
        def("URIBL black", "black.uribl.com".into(), TargetKind::Domain),
    ]
}

/// `Name=zone=ip|domain,...` from `DLV_BLOCKLISTS`.
pub fn parse_override(raw: &str) -> Vec<ListDef> {
    raw.split(',')
        .filter_map(|entry| {
            let mut parts = entry.trim().splitn(3, '=');
            let name = parts.next()?.trim();
            let zone = parts.next()?.trim();
            let kind = match parts.next().map(|k| k.trim().to_ascii_lowercase()).as_deref() {
                Some("domain") => TargetKind::Domain,
                _ => TargetKind::Ip,
            };
            (!name.is_empty() && !zone.is_empty()).then(|| ListDef {
                name: name.to_string(),
                zone: zone.to_string(),
                kind,
            })
        })
        .collect()
}

fn spamhaus_meaning(zone: &str, code: Ipv4Addr) -> Option<&'static str> {
    let o = code.octets();
    if zone.contains("zen.") {
        return Some(match o[3] {
            2 => "SBL spam source",
            3 => "CSS snowshoe/compromised",
            4..=7 => "XBL exploited host",
            9 => "DROP/EDROP",
            10 | 11 => "PBL end-user address space",
            _ => "ZEN listed",
        });
    }
    if zone.contains("dbl.") {
        return Some(match o[3] {
            2 => "DBL spam domain",
            4 => "DBL phishing domain",
            5 => "DBL malware domain",
            6 => "DBL botnet C&C domain",
            102 => "DBL abused legit spam",
            103 => "DBL abused redirector",
            104 => "DBL abused legit phish",
            105 => "DBL abused legit malware",
            106 => "DBL abused legit botnet C&C",
            _ => "DBL listed",
        });
    }
    None
}

/// Interpret DNSBL answers.
pub fn classify(zone: &str, answers: &[Ipv4Addr]) -> Verdict {
    if answers.is_empty() {
        return Verdict {
            kind: VerdictKind::Clean,
            codes: vec![],
            detail: "no A record (not listed)".into(),
        };
    }
    let codes: Vec<String> = answers.iter().map(|a| a.to_string()).collect();
    if let Some(code) = answers.iter().find(|a| a.octets()[..3] == [127, 255, 255]) {
        let why = match code.octets()[3] {
            252 => "query malformed / typing error",
            254 => "query refused: public or open resolver (set DLV_RESOLVER or a DQS key)",
            255 => "query refused: excessive queries from this resolver",
            _ => "query refused by the list",
        };
        return Verdict {
            kind: VerdictKind::Refused,
            codes,
            detail: why.into(),
        };
    }
    if zone.contains("uribl") && answers.iter().any(|a| *a == Ipv4Addr::new(127, 0, 0, 1)) {
        return Verdict {
            kind: VerdictKind::Refused,
            codes,
            detail: "URIBL: query refused for this resolver".into(),
        };
    }
    if answers.iter().any(|a| a.octets()[0] != 127) {
        return Verdict {
            kind: VerdictKind::Unknown,
            codes,
            detail: "answer outside 127.0.0.0/8 (resolver hijack or wildcard)".into(),
        };
    }
    let meanings: Vec<&str> = answers
        .iter()
        .filter_map(|a| spamhaus_meaning(zone, *a))
        .collect();
    Verdict {
        kind: VerdictKind::Listed,
        codes,
        detail: if meanings.is_empty() {
            "listed".into()
        } else {
            meanings.join("; ")
        },
    }
}

async fn lookup(dns: &Dns, list: &ListDef, target: &str, label: &str) -> BlocklistResult {
    let query = format!("{label}.{}", list.zone);
    let verdict = match dns.a(&query).await {
        Ok(answers) => classify(&list.zone, &answers),
        Err(e) => Verdict {
            kind: VerdictKind::Unknown,
            codes: vec![],
            detail: format!("lookup failed: {e}"),
        },
    };
    BlocklistResult {
        target: target.to_string(),
        target_kind: list.kind,
        list: list.name.clone(),
        zone: list.zone.clone(),
        verdict,
    }
}

async fn store(pool: &PgPool, r: &BlocklistResult) -> Result<()> {
    sqlx::query(
        "INSERT INTO dlv_blocklist_results (id, target, target_kind, list_name, zone, verdict, codes, detail)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::new_v4())
    .bind(&r.target)
    .bind(r.target_kind.as_str())
    .bind(&r.list)
    .bind(&r.zone)
    .bind(r.verdict.kind.as_str())
    .bind(&r.verdict.codes)
    .bind(&r.verdict.detail)
    .execute(pool)
    .await?;
    Ok(())
}

/// Check every configured IP and domain against every matching list; store
/// and return the results.
pub async fn run(state: &AppState, ips: &[IpAddr], domains: &[String]) -> Result<Vec<BlocklistResult>> {
    let lists = match &state.cfg.blocklists_override {
        Some(raw) => parse_override(raw),
        None => default_lists(state.cfg.spamhaus_dqs_key.as_deref()),
    };
    let mut out = Vec::new();
    for list in &lists {
        match list.kind {
            TargetKind::Ip => {
                for ip in ips {
                    let r = lookup(&state.dns, list, &ip.to_string(), &dnsbl_label(*ip)).await;
                    store(&state.pool, &r).await?;
                    out.push(r);
                }
            }
            TargetKind::Domain => {
                for d in domains {
                    let r = lookup(&state.dns, list, d, d).await;
                    store(&state.pool, &r).await?;
                    out.push(r);
                }
            }
        }
    }
    for r in &out {
        tracing::info!(target = %r.target, list = %r.list, verdict = r.verdict.kind.as_str(), detail = %r.verdict.detail, "blocklist");
    }
    Ok(out)
}
