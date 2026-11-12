//! DMARC aggregate reports (RFC 7489 Appendix C): gzip/zip XML attachments.

use mail_parser::Message;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;

use crate::error::ReportError;
use crate::unpack::documents;

#[derive(Debug, Clone, Default, Serialize)]
pub struct AuthEntry {
    pub domain: String,
    pub result: String,
    /// DKIM selector or SPF scope.
    pub extra: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DmarcRow {
    pub source_ip: String,
    pub count: u64,
    pub disposition: String,
    pub dkim_eval: String,
    pub spf_eval: String,
    pub header_from: String,
    pub envelope_from: Option<String>,
    pub envelope_to: Option<String>,
    pub auth_dkim: Vec<AuthEntry>,
    pub auth_spf: Vec<AuthEntry>,
}

impl DmarcRow {
    /// DMARC passes when either aligned mechanism passes.
    pub fn passed(&self) -> bool {
        self.dkim_eval == "pass" || self.spf_eval == "pass"
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DmarcAggregate {
    pub org_name: String,
    pub email: Option<String>,
    pub report_id: String,
    pub begin: i64,
    pub end: i64,
    pub domain: String,
    pub adkim: Option<String>,
    pub aspf: Option<String>,
    pub policy: Option<String>,
    pub subdomain_policy: Option<String>,
    pub pct: Option<u32>,
    pub records: Vec<DmarcRow>,
    #[serde(skip)]
    pub raw_xml: String,
}

/// Pass/fail totals weighted by message count.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DmarcStats {
    pub total: u64,
    pub pass: u64,
    pub fail: u64,
    pub dkim_pass: u64,
    pub spf_pass: u64,
}

impl DmarcAggregate {
    pub fn stats(&self) -> DmarcStats {
        let mut s = DmarcStats::default();
        for r in &self.records {
            s.total += r.count;
            if r.passed() {
                s.pass += r.count;
            } else {
                s.fail += r.count;
            }
            if r.dkim_eval == "pass" {
                s.dkim_pass += r.count;
            }
            if r.spf_eval == "pass" {
                s.spf_pass += r.count;
            }
        }
        s
    }
}

fn looks_like_dmarc_xml(doc: &[u8]) -> bool {
    let head = &doc[..doc.len().min(2048)];
    let text = String::from_utf8_lossy(head);
    text.contains("<feedback")
}

/// Extracts and parses every aggregate report attached to the message.
pub fn extract_reports(message: &Message<'_>) -> Result<Vec<DmarcAggregate>, ReportError> {
    documents(message, looks_like_dmarc_xml)?
        .into_iter()
        .map(|doc| {
            let xml = String::from_utf8(doc).map_err(|_| ReportError::Xml("report is not UTF-8".into()))?;
            parse_xml(&xml)
        })
        .collect()
}

/// Streaming parse keyed by element path (`feedback/record/row/source_ip`).
pub fn parse_xml(xml: &str) -> Result<DmarcAggregate, ReportError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut path: Vec<String> = Vec::new();
    let mut report = DmarcAggregate {
        raw_xml: xml.to_owned(),
        ..DmarcAggregate::default()
    };
    let mut row = DmarcRow::default();
    let mut entry = AuthEntry::default();
    let mut text = String::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|e| ReportError::Xml(format!("at byte {}: {e}", reader.buffer_position())))?;
        match event {
            Event::Start(e) => {
                path.push(e.local_name().as_ref().to_owned());
                text.clear();
                let p = path.join("/");
                if p == "feedback/record" {
                    row = DmarcRow::default();
                } else if p == "feedback/record/auth_results/dkim" || p == "feedback/record/auth_results/spf" {
                    entry = AuthEntry::default();
                }
            }
            Event::Text(t) => text.push_str(&t.xml10_content()),
            Event::CData(c) => text.push_str(&c),
            Event::GeneralRef(r) => {
                if let Ok(Some(ch)) = r.resolve_char_ref() {
                    text.push(ch);
                } else {
                    text.push_str(match &*r {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Event::End(_) => {
                let p = path.join("/");
                let value = text.trim().to_owned();
                text.clear();
                apply(&mut report, &mut row, &mut entry, &p, value);
                path.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if report.report_id.is_empty() && report.records.is_empty() {
        return Err(ReportError::Xml("not a DMARC aggregate report".into()));
    }
    Ok(report)
}

fn apply(report: &mut DmarcAggregate, row: &mut DmarcRow, entry: &mut AuthEntry, path: &str, value: String) {
    let lower = value.to_lowercase();
    match path {
        "feedback/report_metadata/org_name" => report.org_name = value,
        "feedback/report_metadata/email" => report.email = Some(value),
        "feedback/report_metadata/report_id" => report.report_id = value,
        "feedback/report_metadata/date_range/begin" => report.begin = value.parse().unwrap_or(0),
        "feedback/report_metadata/date_range/end" => report.end = value.parse().unwrap_or(0),
        "feedback/policy_published/domain" => report.domain = lower,
        "feedback/policy_published/adkim" => report.adkim = Some(lower),
        "feedback/policy_published/aspf" => report.aspf = Some(lower),
        "feedback/policy_published/p" => report.policy = Some(lower),
        "feedback/policy_published/sp" => report.subdomain_policy = Some(lower),
        "feedback/policy_published/pct" => report.pct = value.parse().ok(),
        "feedback/record/row/source_ip" => row.source_ip = value,
        "feedback/record/row/count" => row.count = value.parse().unwrap_or(0),
        "feedback/record/row/policy_evaluated/disposition" => row.disposition = lower,
        "feedback/record/row/policy_evaluated/dkim" => row.dkim_eval = lower,
        "feedback/record/row/policy_evaluated/spf" => row.spf_eval = lower,
        "feedback/record/identifiers/header_from" => row.header_from = lower,
        "feedback/record/identifiers/envelope_from" => row.envelope_from = Some(lower),
        "feedback/record/identifiers/envelope_to" => row.envelope_to = Some(lower),
        "feedback/record/auth_results/dkim/domain" | "feedback/record/auth_results/spf/domain" => entry.domain = lower,
        "feedback/record/auth_results/dkim/result" | "feedback/record/auth_results/spf/result" => entry.result = lower,
        "feedback/record/auth_results/dkim/selector" | "feedback/record/auth_results/spf/scope" => entry.extra = Some(value),
        "feedback/record/auth_results/dkim" => row.auth_dkim.push(std::mem::take(entry)),
        "feedback/record/auth_results/spf" => row.auth_spf.push(std::mem::take(entry)),
        "feedback/record" => report.records.push(std::mem::take(row)),
        _ => {}
    }
}
