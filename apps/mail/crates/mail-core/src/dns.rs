//! The DNS records a sending domain must publish, and their real verification
//! through the system resolver (hickory).

use hickory_resolver::proto::rr::RData;
use hickory_resolver::{Resolver, TokioResolver};

use crate::config::CoreConfig;
use crate::error::{CoreError, Result};
use crate::model::{DnsRecord, Domain};

const STATUS_NOT_STARTED: &str = "not_started";
const STATUS_VERIFIED: &str = "verified";
const STATUS_FAILED: &str = "failed";
const STATUS_PENDING: &str = "pending";

/// Records for a new domain, all `not_started`.
pub fn initial_records(
    cfg: &CoreConfig,
    return_path: &str,
    selector: &str,
    public_key_b64: &str,
) -> Vec<DnsRecord> {
    let rec =
        |record: &str, name: &str, rtype: &str, value: String, priority: Option<u16>| DnsRecord {
            record: record.into(),
            name: name.into(),
            record_type: rtype.into(),
            ttl: "Auto".into(),
            status: STATUS_NOT_STARTED.into(),
            value,
            priority,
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
        let fqdn = format!("{}.{}.", record.name, domain.name);
        let ok = match record.record_type.as_str() {
            "TXT" => txt_matches(&resolver, &fqdn, record).await?,
            "MX" => mx_matches(&resolver, &fqdn, &record.value).await?,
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
            found.iter().any(|v| squash(v) == want)
        }
        "DMARC" => found.iter().any(|v| squash(v).starts_with("v=dmarc1")),
        _ => false,
    })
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
