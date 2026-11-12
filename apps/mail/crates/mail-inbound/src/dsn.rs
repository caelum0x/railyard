//! Delivery Status Notifications (RFC 3464): `multipart/report;
//! report-type=delivery-status` with a `message/delivery-status` part.

use mail_parser::Message;

use crate::error::ReportError;
use crate::fields::{find_part, get, parse_groups, part_text, typed_value, unbracket};

#[derive(Debug, Clone, Default)]
pub struct DsnRecipient {
    pub final_recipient: String,
    pub original_recipient: Option<String>,
    /// `failed`, `delayed`, `delivered`, `relayed` or `expanded`.
    pub action: String,
    /// Enhanced status such as `5.1.1`; empty if absent.
    pub status: String,
    pub diagnostic_code: Option<String>,
    pub remote_mta: Option<String>,
    pub last_attempt_date: Option<String>,
}

impl DsnRecipient {
    /// A hard bounce is a permanent failure: `failed` with a 5.x.x status
    /// (or a 5xx diagnostic when the status is missing).
    pub fn is_hard(&self) -> bool {
        if self.action != "failed" {
            return false;
        }
        if let Some(class) = self.status.chars().next() {
            return class == '5';
        }
        self.diagnostic_code
            .as_deref()
            .and_then(|d| d.split_whitespace().next())
            .is_some_and(|code| code.starts_with('5'))
    }

    /// True for `failed` and `delayed`; delivery confirmations are not bounces.
    pub fn is_bounce(&self) -> bool {
        matches!(self.action.as_str(), "failed" | "delayed")
    }
}

#[derive(Debug, Clone, Default)]
pub struct Dsn {
    pub reporting_mta: Option<String>,
    pub recipients: Vec<DsnRecipient>,
}

/// True when the message is structured as a DSN.
pub fn is_dsn(message: &Message<'_>) -> bool {
    let typed = message.content_type().is_some_and(|ct| {
        ct.ctype().eq_ignore_ascii_case("multipart")
            && ct.subtype().is_some_and(|s| s.eq_ignore_ascii_case("report"))
            && ct
                .attribute("report-type")
                .is_some_and(|r| r.eq_ignore_ascii_case("delivery-status"))
    });
    typed || find_part(message, "message", "delivery-status").is_some()
}

/// Parses the `message/delivery-status` part.
pub fn parse_dsn(message: &Message<'_>) -> Result<Dsn, ReportError> {
    let part = find_part(message, "message", "delivery-status")
        .ok_or(ReportError::MissingPart("message/delivery-status"))?;
    let text = part_text(&part);
    let groups = parse_groups(&text);
    if groups.is_empty() {
        return Err(ReportError::Invalid("empty delivery-status body".into()));
    }
    let mut dsn = Dsn::default();
    let mut iter = groups.into_iter();
    let mut first = iter.next().unwrap_or_default();
    // The first group is per-message unless it already names a recipient.
    if get(&first, "final-recipient").is_none() && get(&first, "action").is_none() {
        dsn.reporting_mta = get(&first, "reporting-mta").map(|v| typed_value(v).to_owned());
        first = match iter.next() {
            Some(g) => g,
            None => return Ok(dsn),
        };
    }
    for group in std::iter::once(first).chain(iter) {
        let Some(final_rcpt) = get(&group, "final-recipient") else {
            continue;
        };
        dsn.recipients.push(DsnRecipient {
            final_recipient: unbracket(typed_value(final_rcpt)).to_owned(),
            original_recipient: get(&group, "original-recipient").map(|v| unbracket(typed_value(v)).to_owned()),
            action: get(&group, "action").unwrap_or("").to_lowercase(),
            status: get(&group, "status").unwrap_or("").trim().to_owned(),
            diagnostic_code: get(&group, "diagnostic-code").map(|v| typed_value(v).to_owned()),
            remote_mta: get(&group, "remote-mta").map(|v| typed_value(v).to_owned()),
            last_attempt_date: get(&group, "last-attempt-date").map(str::to_owned),
        });
    }
    if dsn.recipients.is_empty() {
        return Err(ReportError::Invalid("no per-recipient fields".into()));
    }
    Ok(dsn)
}

/// Best-effort classification of a non-RFC 3464 bounce from its text:
/// looks for a 5xx reply code or 5.x.x status in the body.
pub fn classify_plain_bounce(message: &Message<'_>) -> (bool, String) {
    let body = message.body_text(0).map(|t| t.into_owned()).unwrap_or_default();
    let mut hard = false;
    let mut evidence = String::new();
    for token in body.split_whitespace() {
        let t = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.');
        let is_code = t.len() == 3 && t.starts_with('5') && t.bytes().all(|b| b.is_ascii_digit());
        let is_status = t.starts_with("5.") && t.matches('.').count() == 2 && t.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        if is_code || is_status {
            hard = true;
            evidence = t.to_owned();
            break;
        }
    }
    let summary: String = body.chars().take(200).collect();
    (hard, if evidence.is_empty() { summary } else { format!("{evidence}: {summary}") })
}
