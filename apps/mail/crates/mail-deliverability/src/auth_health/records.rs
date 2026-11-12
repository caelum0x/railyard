//! DKIM, DMARC, MTA-STS, TLS-RPT and BIMI record checks.

use mail_auth_lib::dmarc::{DmarcRecord, Policy};
use mail_auth_lib::dns::TxtRecordParser;
use mail_auth_lib::mta_sts::{MtaStsRecord, TlsRptRecord};

use super::{AuthResult, SigningKey, Status};
use crate::dns::Dns;

fn dns_fail(domain: &str, check: &'static str, e: impl std::fmt::Display) -> AuthResult {
    AuthResult::new(domain, check, Status::Fail, format!("lookup failed: {e}"))
}

/// `p=` value of a DKIM TXT record with whitespace removed.
fn dkim_public_key(txt: &str) -> Option<String> {
    txt.split(';')
        .map(str::trim)
        .find_map(|tag| tag.strip_prefix("p="))
        .map(|p| p.chars().filter(|c| !c.is_whitespace()).collect())
}

pub async fn dkim(dns: &Dns, domain: &str, key: &SigningKey) -> AuthResult {
    let name = format!("{}._domainkey.{domain}", key.selector);
    let txts = match dns.txt(&name).await {
        Ok(t) => t,
        Err(e) => return dns_fail(domain, "dkim", e),
    };
    let Some(record) = txts.iter().find(|t| t.contains("p=")) else {
        return AuthResult::new(domain, "dkim", Status::Fail, format!("no DKIM record at {name}"));
    };
    let published = dkim_public_key(record).unwrap_or_default();
    if published.is_empty() {
        return AuthResult::new(domain, "dkim", Status::Fail, format!("{name} has an empty p= (key revoked)"));
    }
    let expected: String = key.public_key_b64.chars().filter(|c| !c.is_whitespace()).collect();
    if expected.is_empty() {
        return AuthResult::new(
            domain,
            "dkim",
            Status::Warn,
            format!("selector {} published; no signing key on file to compare", key.selector),
        );
    }
    if published == expected {
        AuthResult::new(domain, "dkim", Status::Ok, format!("selector {} matches signing key", key.selector))
    } else {
        AuthResult::new(
            domain,
            "dkim",
            Status::Fail,
            format!("selector {} published key differs from the key we sign with", key.selector),
        )
    }
}

pub async fn dmarc(dns: &Dns, domain: &str) -> AuthResult {
    let txts = match dns.txt(&format!("_dmarc.{domain}")).await {
        Ok(t) => t,
        Err(e) => return dns_fail(domain, "dmarc", e),
    };
    let records: Vec<&String> = txts
        .iter()
        .filter(|t| t.trim().to_ascii_lowercase().starts_with("v=dmarc1"))
        .collect();
    let record = match records.as_slice() {
        [one] => one,
        [] => return AuthResult::new(domain, "dmarc", Status::Fail, "no DMARC record"),
        _ => return AuthResult::new(domain, "dmarc", Status::Fail, "more than one DMARC record"),
    };
    let parsed = match DmarcRecord::parse(record.as_bytes()) {
        Ok(p) => p,
        Err(e) => return AuthResult::new(domain, "dmarc", Status::Fail, format!("invalid record: {e:?}")),
    };
    let (status, policy) = match parsed.p {
        Policy::Reject => (Status::Ok, "reject"),
        Policy::Quarantine => (Status::Ok, "quarantine"),
        Policy::None => (Status::Warn, "none"),
        _ => (Status::Warn, "unspecified"),
    };
    let rua = if parsed.rua.is_empty() {
        "no rua (no aggregate reports)".to_string()
    } else {
        format!("{} rua destination(s)", parsed.rua.len())
    };
    AuthResult::new(domain, "dmarc", status, format!("p={policy}; {rua}"))
}

pub async fn mta_sts(dns: &Dns, http: &reqwest::Client, domain: &str) -> AuthResult {
    let txts = match dns.txt(&format!("_mta-sts.{domain}")).await {
        Ok(t) => t,
        Err(e) => return dns_fail(domain, "mta_sts", e),
    };
    let Some(record) = txts.iter().find(|t| t.to_ascii_lowercase().contains("v=stsv1")) else {
        return AuthResult::new(domain, "mta_sts", Status::Skip, "not published");
    };
    let id = match MtaStsRecord::parse(record.as_bytes()) {
        Ok(r) => r.id,
        Err(e) => return AuthResult::new(domain, "mta_sts", Status::Fail, format!("invalid record: {e:?}")),
    };
    let url = format!("https://mta-sts.{domain}/.well-known/mta-sts.txt");
    let body = match http.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => resp.text().await.unwrap_or_default(),
        Ok(resp) => {
            return AuthResult::new(domain, "mta_sts", Status::Fail, format!("policy fetch {url}: HTTP {}", resp.status()))
        }
        Err(e) => return AuthResult::new(domain, "mta_sts", Status::Fail, format!("policy fetch {url}: {e}")),
    };
    let field = |key: &str| {
        body.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim().to_string())
    };
    if field("version").map(|v| v.eq_ignore_ascii_case("STSv1")) != Some(true) {
        return AuthResult::new(domain, "mta_sts", Status::Fail, "policy file lacks `version: STSv1`");
    }
    let mode = field("mode").unwrap_or_else(|| "missing".into());
    let status = match mode.as_str() {
        "enforce" => Status::Ok,
        "testing" => Status::Warn,
        _ => Status::Fail,
    };
    AuthResult::new(domain, "mta_sts", status, format!("id={id}; mode={mode}"))
}

pub async fn tls_rpt(dns: &Dns, domain: &str) -> AuthResult {
    let txts = match dns.txt(&format!("_smtp._tls.{domain}")).await {
        Ok(t) => t,
        Err(e) => return dns_fail(domain, "tls_rpt", e),
    };
    let Some(record) = txts.iter().find(|t| t.to_ascii_lowercase().contains("v=tlsrptv1")) else {
        return AuthResult::new(domain, "tls_rpt", Status::Skip, "not published");
    };
    match TlsRptRecord::parse(record.as_bytes()) {
        Ok(r) => AuthResult::new(domain, "tls_rpt", Status::Ok, format!("{} rua destination(s)", r.rua.len())),
        Err(e) => AuthResult::new(domain, "tls_rpt", Status::Fail, format!("invalid record: {e:?}")),
    }
}

pub async fn bimi(dns: &Dns, domain: &str) -> AuthResult {
    let txts = match dns.txt(&format!("default._bimi.{domain}")).await {
        Ok(t) => t,
        Err(e) => return dns_fail(domain, "bimi", e),
    };
    match txts.iter().find(|t| t.to_ascii_lowercase().starts_with("v=bimi1")) {
        Some(r) => {
            let has_logo = r.split(';').any(|t| t.trim().starts_with("l=") && t.trim().len() > 2);
            let status = if has_logo { Status::Ok } else { Status::Warn };
            AuthResult::new(domain, "bimi", status, if has_logo { "published with logo" } else { "published without l=" })
        }
        None => AuthResult::new(domain, "bimi", Status::Skip, "not published (optional)"),
    }
}
