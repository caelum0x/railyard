//! The DNS records a customer must publish so OCI can sign and send for
//! their domain, and the SPF include that matches our OCI region.

use serde::{Deserialize, Serialize};

use crate::models::{Dkim, EmailReturnPath};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsRecord {
    /// `CNAME` or `TXT`.
    pub kind: String,
    /// Fully qualified owner name.
    pub name: String,
    pub value: String,
    /// What this record is for, in plain words for the customer UI.
    pub purpose: String,
}

/// Oracle publishes one SPF include per geography.
pub fn spf_include_for_region(region: &str) -> &'static str {
    let r = region.to_lowercase();
    if r.starts_with("eu-") || r.starts_with("uk-") {
        "eu.rp.oracleemaildelivery.com"
    } else if r.starts_with("ap-")
        || r.starts_with("me-")
        || r.starts_with("af-")
        || r.starts_with("il-")
    {
        "ap.rp.oracleemaildelivery.com"
    } else {
        "rp.oracleemaildelivery.com"
    }
}

/// Everything we show after a customer adds a domain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomerDnsRecords {
    pub domain: String,
    pub records: Vec<DnsRecord>,
}

impl CustomerDnsRecords {
    /// `own_dkim` is our own `(selector, public key TXT value)` when we keep
    /// signing in addition to OCI (see README). `return_path` is OCI's custom
    /// return-path CNAME when one was created.
    pub fn build(
        domain: &str,
        region: &str,
        oci_dkim: Option<&Dkim>,
        own_dkim: Option<(&str, &str)>,
        return_path: Option<&EmailReturnPath>,
        dmarc_rua: &str,
    ) -> Self {
        let domain = domain.trim_end_matches('.').to_lowercase();
        let mut records = Vec::new();
        if let Some(d) = oci_dkim {
            if let (Some(name), Some(target)) = (&d.dns_subdomain_name, &d.cname_record_value) {
                records.push(DnsRecord {
                    kind: "CNAME".into(),
                    name: name.trim_end_matches('.').to_owned(),
                    value: target.clone(),
                    purpose: "DKIM key managed by Oracle Email Delivery (signs mail sent through the relay)".into(),
                });
            }
        }
        if let Some((selector, txt)) = own_dkim {
            records.push(DnsRecord {
                kind: "TXT".into(),
                name: format!("{selector}._domainkey.{domain}"),
                value: txt.to_owned(),
                purpose: "DKIM key managed by Scribase Mail (our own signature, relay-independent)"
                    .into(),
            });
        }
        let mut spf_includes = vec![format!("include:{}", spf_include_for_region(region))];
        if let Some(rp) = return_path {
            if let (Some(name), Some(target)) = (&rp.dns_subdomain_name, &rp.cname_record_value) {
                records.push(DnsRecord {
                    kind: "CNAME".into(),
                    name: name.trim_end_matches('.').to_owned(),
                    value: target.clone(),
                    purpose: "Custom return path: bounces keep your domain in the envelope sender (SPF alignment)".into(),
                });
            }
            spf_includes.push("include:_spf.scribase.com".into());
        }
        records.push(DnsRecord {
            kind: "TXT".into(),
            name: domain.clone(),
            value: format!("v=spf1 {} ~all", spf_includes.join(" ")),
            purpose: "SPF: authorises Oracle's sending servers for your domain (merge into an existing SPF record if you have one)".into(),
        });
        records.push(DnsRecord {
            kind: "TXT".into(),
            name: format!("_dmarc.{domain}"),
            value: format!("v=DMARC1; p=none; rua=mailto:{dmarc_rua}; fo=1"),
            purpose: "DMARC: start at p=none, we collect the aggregate reports; move to quarantine/reject once aligned".into(),
        });
        CustomerDnsRecords { domain, records }
    }
}
