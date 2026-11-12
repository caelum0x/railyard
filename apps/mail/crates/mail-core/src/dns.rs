//! The DNS records a sending domain must publish, and their real verification
//! through the system resolver (hickory).

use hickory_resolver::proto::rr::{RData, RecordType};
use hickory_resolver::{Resolver, TokioResolver};

use crate::config::CoreConfig;
use crate::error::{CoreError, Result};
use crate::model::{DnsRecord, Domain};

pub const STATUS_NOT_STARTED: &str = "not_started";
pub const STATUS_VERIFIED: &str = "verified";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_PENDING: &str = "pending";

/// Record name meaning "the domain itself" (Resend shows the bare domain;
/// we use the conventional `@`).
pub const APEX: &str = "@";

/// Build a `DnsRecord` in the `not_started` state.
pub fn record(
    kind: &str,
    name: &str,
    rtype: &str,
    value: String,
    priority: Option<u16>,
    purpose: Option<&str>,
) -> DnsRecord {
    DnsRecord {
        record: kind.into(),
        name: name.into(),
        record_type: rtype.into(),
        ttl: "Auto".into(),
        status: STATUS_NOT_STARTED.into(),
        value,
        priority,
        purpose: purpose.map(str::to_owned),
    }
}

/// Turn a fully qualified owner name into the relative form we store
/// (`scribase._domainkey.example.com` → `scribase._domainkey`, apex → `@`).
pub fn relative_name(fqdn: &str, domain: &str) -> String {
    let owner = fqdn.trim_end_matches('.').to_ascii_lowercase();
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    if owner == domain {
        return APEX.into();
    }
    owner
        .strip_suffix(&format!(".{domain}"))
        .map(str::to_owned)
        .unwrap_or(owner)
}

/// Absolute owner name (trailing dot) for a stored record.
fn fqdn(record_name: &str, domain: &str) -> String {
    if record_name.is_empty() || record_name == APEX {
        format!("{domain}.")
    } else {
        format!("{record_name}.{domain}.")
    }
}

/// Records for a new domain, all `not_started`.
pub fn initial_records(
    cfg: &CoreConfig,
    return_path: &str,
    selector: &str,
    public_key_b64: &str,
) -> Vec<DnsRecord> {
    let rec = |kind: &str, name: &str, rtype: &str, value: String, priority: Option<u16>| {
        record(kind, name, rtype, value, priority, None)
    };
    let mut records = vec![rec(
        "DKIM",
        &format!("{selector}._domainkey"),
        "TXT",
        format!("v=DKIM1; k=rsa; p={public_key_b64}"),
        None,
    )];
    if let Some(mx) = &cfg.return_path_mx {
        records.push(rec("SPF", return_path, "MX", mx.clone(), Some(10)));
    }
    records.push(rec("SPF", return_path, "TXT", cfg.spf_value.clone(), None));
    records.push(rec(
        "DMARC",
        "_dmarc",
        "TXT",
        "v=DMARC1; p=none;".into(),
        None,
    ));
    records
}

/// Outcome of a verification pass.
pub struct Verification {
    pub status: String,
    pub records: Vec<DnsRecord>,
}

/// Look every record up for real. DKIM and SPF TXT are required for the
/// domain to be `verified`; MX and DMARC are reported but not required.
pub async fn verify_domain(domain: &Domain) -> Result<Verification> {
    let resolver = Resolver::builder_tokio()
        .map_err(|e| CoreError::Dns(e.to_string()))?
        .build()
        .map_err(|e| CoreError::Dns(e.to_string()))?;

    let mut records = domain.records.0.clone();
    for record in &mut records {
        let fqdn = fqdn(&record.name, &domain.name);
        let ok = match record.record_type.as_str() {
            "TXT" => txt_matches(&resolver, &fqdn, record).await?,
            "MX" => mx_matches(&resolver, &fqdn, &record.value).await?,
            "CNAME" => cname_matches(&resolver, &fqdn, &record.value).await?,
            _ => false,
        };
        record.status = if ok { STATUS_VERIFIED } else { STATUS_FAILED }.into();
    }

    let required =
        |r: &DnsRecord| r.record == "DKIM" || (r.record == "SPF" && r.record_type == "TXT");
    let required_ok = records
        .iter()
        .filter(|r| required(r))
        .filter(|r| r.status == STATUS_VERIFIED)
        .count();
    let required_total = records.iter().filter(|r| required(r)).count();
    let status = if required_ok == required_total {
        STATUS_VERIFIED
    } else if required_ok > 0 {
        STATUS_PENDING
    } else {
        STATUS_FAILED
    };
    Ok(Verification {
        status: status.into(),
        records,
    })
}

async fn txt_lookup(resolver: &TokioResolver, fqdn: &str) -> Result<Vec<String>> {
    match resolver.txt_lookup(fqdn).await {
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
        Err(e) => Err(CoreError::Dns(format!("{fqdn}: {e}"))),
    }
}

async fn txt_matches(resolver: &TokioResolver, fqdn: &str, record: &DnsRecord) -> Result<bool> {
    let found = txt_lookup(resolver, fqdn).await?;
    Ok(match record.record.as_str() {
        "DKIM" => {
            let want = dkim_tag(&record.value, "p").unwrap_or_default();
            found
                .iter()
                .any(|v| dkim_tag(v, "p").as_deref() == Some(want.as_str()))
        }
        "SPF" => {
            let want = squash(&record.value);
            found.iter().any(|v| spf_satisfies(&squash(v), &want))
        }
        "DMARC" => found.iter().any(|v| squash(v).starts_with("v=dmarc1")),
        _ => false,
    })
}

/// A published SPF record satisfies ours when it is identical, or when it is
/// a valid `v=spf1` record that carries every `include:` we asked for (the
/// customer merged our include into an existing record, which is what we
/// tell them to do).
fn spf_satisfies(published: &str, wanted: &str) -> bool {
    if published == wanted {
        return true;
    }
    if !published.starts_with("v=spf1") {
        return false;
    }
    let includes: Vec<&str> = wanted
        .split([' ', '~', '-', '?', '+'])
        .filter(|tok| tok.starts_with("include:"))
        .collect();
    !includes.is_empty() && includes.iter().all(|inc| published.contains(inc))
}

async fn cname_matches(resolver: &TokioResolver, fqdn: &str, target: &str) -> Result<bool> {
    let want = target.trim_end_matches('.').to_ascii_lowercase();
    match resolver.lookup(fqdn, RecordType::CNAME).await {
        Ok(lookup) => Ok(lookup.answers().iter().any(|r| match &r.data {
            RData::CNAME(c) => c
                .to_utf8()
                .trim_end_matches('.')
                .eq_ignore_ascii_case(&want),
            _ => false,
        })),
        Err(e) if e.is_no_records_found() => Ok(false),
        Err(e) => Err(CoreError::Dns(format!("{fqdn}: {e}"))),
    }
}

async fn mx_matches(resolver: &TokioResolver, fqdn: &str, host: &str) -> Result<bool> {
    let want = host.trim_end_matches('.').to_ascii_lowercase();
    match resolver.mx_lookup(fqdn).await {
        Ok(lookup) => Ok(lookup.answers().iter().any(|r| match &r.data {
            RData::MX(mx) => mx
                .exchange
                .to_utf8()
                .trim_end_matches('.')
                .eq_ignore_ascii_case(&want),
            _ => false,
        })),
        Err(e) if e.is_no_records_found() => Ok(false),
        Err(e) => Err(CoreError::Dns(format!("{fqdn}: {e}"))),
    }
}

/// Pull one tag value out of a `k=v; k=v` DKIM record, whitespace removed.
fn dkim_tag(record: &str, tag: &str) -> Option<String> {
    record.split(';').find_map(|part| {
        let (k, v) = part.split_once('=')?;
        (k.trim() == tag).then(|| {
            v.chars()
                .filter(|c| !c.is_whitespace() && *c != '"')
                .collect()
        })
    })
}

fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '"')
        .collect::<String>()
        .to_ascii_lowercase()
}
