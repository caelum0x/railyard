//! Incoming SMTP TLS reports (RFC 8460): JSON, optionally gzipped.

use mail_parser::Message;
use serde::Serialize;
use serde_json::Value;

use crate::error::ReportError;
use crate::unpack::documents;

#[derive(Debug, Clone, Default, Serialize)]
pub struct TlsPolicySummary {
    pub policy_type: String,
    pub policy_domain: String,
    pub policy_string: Vec<String>,
    pub mx_host: Vec<String>,
    pub successful: u64,
    pub failed: u64,
    pub failure_details: Vec<Value>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TlsRptReport {
    pub organization_name: String,
    pub contact_info: Option<String>,
    pub report_id: String,
    pub start_datetime: String,
    pub end_datetime: String,
    pub policies: Vec<TlsPolicySummary>,
    pub raw: Value,
}

impl TlsRptReport {
    /// The domain this report is about (first policy's domain).
    pub fn domain(&self) -> Option<&str> {
        self.policies.first().map(|p| p.policy_domain.as_str())
    }

    pub fn totals(&self) -> (u64, u64) {
        self.policies
            .iter()
            .fold((0, 0), |(s, f), p| (s + p.successful, f + p.failed))
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(items)) => items.iter().filter_map(|i| i.as_str().map(str::to_owned)).collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn string(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str()).map(str::to_owned)
}

/// Parses one RFC 8460 report document.
pub fn parse_json(doc: &[u8]) -> Result<TlsRptReport, ReportError> {
    let raw: Value = serde_json::from_slice(doc).map_err(|e| ReportError::Json(e.to_string()))?;
    let obj = raw.as_object().ok_or_else(|| ReportError::Json("report is not an object".into()))?;
    let range = obj.get("date-range").and_then(|r| r.as_object());
    let policies = obj
        .get("policies")
        .and_then(|p| p.as_array())
        .ok_or_else(|| ReportError::Json("missing policies".into()))?
        .iter()
        .map(|p| {
            let policy = p.get("policy");
            let summary = p.get("summary");
            TlsPolicySummary {
                policy_type: string(policy.and_then(|x| x.get("policy-type"))).unwrap_or_default(),
                policy_domain: string(policy.and_then(|x| x.get("policy-domain"))).unwrap_or_default().to_lowercase(),
                policy_string: strings(policy.and_then(|x| x.get("policy-string"))),
                mx_host: strings(policy.and_then(|x| x.get("mx-host"))),
                successful: summary.and_then(|s| s.get("total-successful-session-count")).and_then(Value::as_u64).unwrap_or(0),
                failed: summary.and_then(|s| s.get("total-failure-session-count")).and_then(Value::as_u64).unwrap_or(0),
                failure_details: p.get("failure-details").and_then(|f| f.as_array()).cloned().unwrap_or_default(),
            }
        })
        .collect();
    Ok(TlsRptReport {
        organization_name: string(obj.get("organization-name")).unwrap_or_default(),
        contact_info: string(obj.get("contact-info")),
        report_id: string(obj.get("report-id")).unwrap_or_default(),
        start_datetime: string(range.and_then(|r| r.get("start-datetime"))).unwrap_or_default(),
        end_datetime: string(range.and_then(|r| r.get("end-datetime"))).unwrap_or_default(),
        policies,
        raw,
    })
}

fn looks_like_json(doc: &[u8]) -> bool {
    doc.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
}

/// Extracts and parses every TLS report attached to (or forming) the message.
pub fn extract_reports(message: &Message<'_>) -> Result<Vec<TlsRptReport>, ReportError> {
    match documents(message, looks_like_json) {
        Ok(docs) => docs.iter().map(|d| parse_json(d)).collect(),
        Err(e) => {
            // Some senders put the JSON straight into a text/plain body.
            if let Some(body) = message.body_text(0) {
                if looks_like_json(body.as_bytes()) {
                    return Ok(vec![parse_json(body.as_bytes())?]);
                }
            }
            Err(e)
        }
    }
}
