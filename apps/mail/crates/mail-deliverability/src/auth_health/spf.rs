//! SPF: exactly one `v=spf1` record, valid syntax (mail-auth parser) and at
//! most 10 DNS-querying terms counted through `include:` and `redirect=`
//! (RFC 7208 section 4.6.4).

use std::collections::HashSet;

use mail_auth_lib::dns::TxtRecordParser;
use mail_auth_lib::spf::SpfRecord;

use super::{AuthResult, Status};
use crate::dns::Dns;

const MAX_LOOKUPS: usize = 10;
const MAX_DEPTH: usize = 10;

/// SPF TXT records at `domain` (only those starting with `v=spf1`).
async fn spf_records(dns: &Dns, domain: &str) -> Result<Vec<String>, String> {
    let txts = dns.txt(domain).await.map_err(|e| e.to_string())?;
    Ok(txts
        .into_iter()
        .filter(|t| t.trim().to_ascii_lowercase().starts_with("v=spf1"))
        .collect())
}

/// Terms that cost a DNS lookup, with the domain to recurse into when the
/// term references another record.
fn lookup_terms(record: &str) -> Vec<(String, Option<String>)> {
    record
        .split_whitespace()
        .skip(1)
        .filter_map(|raw| {
            let term = raw.trim_start_matches(['+', '-', '~', '?']).to_ascii_lowercase();
            let (name, arg) = match term.split_once([':', '=', '/']) {
                Some((n, a)) => (n.to_string(), Some(a.to_string())),
                None => (term.clone(), None),
            };
            match name.as_str() {
                "include" | "redirect" => Some((name, arg.map(|a| a.split('/').next().unwrap_or("").to_string()))),
                "a" | "mx" | "ptr" | "exists" => Some((name, None)),
                _ => None,
            }
        })
        .collect()
}

struct Counter {
    lookups: usize,
    visited: HashSet<String>,
    notes: Vec<String>,
}

async fn count(dns: &Dns, domain: &str, depth: usize, c: &mut Counter) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("include/redirect chain deeper than 10".into());
    }
    if !c.visited.insert(domain.to_string()) {
        c.notes.push(format!("{domain} referenced more than once"));
        return Ok(());
    }
    let records = spf_records(dns, domain).await?;
    let record = match records.as_slice() {
        [one] => one,
        [] => {
            if depth == 0 {
                return Err("no v=spf1 record".into());
            }
            c.notes.push(format!("{domain}: included domain has no SPF record"));
            return Ok(());
        }
        _ => return Err(format!("{domain}: {} SPF records (must be exactly one)", records.len())),
    };
    if let Err(e) = SpfRecord::parse(record.as_bytes()) {
        return Err(format!("{domain}: syntax error: {e:?}"));
    }
    if depth == 0 && record.split_whitespace().any(|t| t.eq_ignore_ascii_case("+all") || t.eq_ignore_ascii_case("all")) {
        c.notes.push("`+all` lets anyone send as this domain".into());
    }
    for (name, target) in lookup_terms(record) {
        c.lookups += 1;
        if c.lookups > MAX_LOOKUPS {
            return Err(format!("more than {MAX_LOOKUPS} DNS lookups"));
        }
        if let (true, Some(t)) = (name == "include" || name == "redirect", target) {
            if !t.is_empty() && !t.contains('%') {
                Box::pin(count(dns, &t, depth + 1, c)).await?;
            }
        }
    }
    Ok(())
}

pub async fn check(dns: &Dns, domain: &str) -> AuthResult {
    let mut c = Counter {
        lookups: 0,
        visited: HashSet::new(),
        notes: Vec::new(),
    };
    match count(dns, domain, 0, &mut c).await {
        Ok(()) => {
            let mut detail = format!("{} of {MAX_LOOKUPS} DNS lookups", c.lookups);
            if !c.notes.is_empty() {
                detail.push_str("; ");
                detail.push_str(&c.notes.join("; "));
            }
            let status = if c.notes.iter().any(|n| n.contains("+all")) {
                Status::Warn
            } else {
                Status::Ok
            };
            AuthResult::new(domain, "spf", status, detail)
        }
        Err(e) => AuthResult::new(domain, "spf", Status::Fail, e),
    }
}
