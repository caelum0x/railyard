//! Abuse Reporting Format (RFC 5965): feedback-loop complaints.

use mail_parser::{Message, MessageParser};

use crate::error::ReportError;
use crate::fields::{find_part, get, parse_groups, part_text, unbracket, verp_id};

#[derive(Debug, Clone, Default)]
pub struct ArfReport {
    /// `abuse`, `fraud`, `virus`, `other`, `not-spam`, ...
    pub feedback_type: String,
    pub user_agent: Option<String>,
    pub version: Option<String>,
    pub original_mail_from: Option<String>,
    pub original_rcpt_to: Option<String>,
    pub arrival_date: Option<String>,
    pub source_ip: Option<String>,
    pub reported_domain: Option<String>,
    pub original_message_id: Option<String>,
    /// Our message id, recovered from VERP (`bounces+<id>@`) or `X-Mail-Id`.
    pub mail_id: Option<String>,
}

/// True when the message is structured as an ARF report.
pub fn is_arf(message: &Message<'_>) -> bool {
    let typed = message.content_type().is_some_and(|ct| {
        ct.ctype().eq_ignore_ascii_case("multipart")
            && ct.subtype().is_some_and(|s| s.eq_ignore_ascii_case("report"))
            && ct
                .attribute("report-type")
                .is_some_and(|r| r.eq_ignore_ascii_case("feedback-report"))
    });
    typed || find_part(message, "message", "feedback-report").is_some()
}

/// Reads `X-Mail-Id`, `Return-Path` and `Message-ID` from the embedded
/// original message (`message/rfc822` or `text/rfc822-headers`).
fn original_headers(message: &Message<'_>, bounce_prefix: &str) -> (Option<String>, Option<String>) {
    let mut message_id = None;
    let mut mail_id = None;
    let mut inspect = |headers: mail_parser::Headers<'_>| {
        if message_id.is_none() {
            message_id = headers.message_id().map(str::to_owned);
        }
        if mail_id.is_none() {
            mail_id = headers
                .get("X-Mail-Id")
                .and_then(|h| h.value().as_text().map(|t| t.trim().to_owned()))
                .or_else(|| {
                    headers
                        .return_path()
                        .and_then(|list| list.first().map(|s| s.to_string()))
                        .and_then(|rp| verp_id(&rp, bounce_prefix).map(str::to_owned))
                });
        }
    };
    if let Some(part) = find_part(message, "message", "rfc822") {
        if let Some(nested) = part.nested() {
            inspect(nested.headers());
        } else {
            let raw = part.decoded();
            if let Some(parsed) = MessageParser::new().parse_headers(raw.as_ref()) {
                inspect(parsed.headers());
            }
        }
    } else if let Some(part) = find_part(message, "text", "rfc822-headers") {
        let raw = part.decoded();
        if let Some(parsed) = MessageParser::new().parse_headers(raw.as_ref()) {
            inspect(parsed.headers());
        }
    }
    (message_id, mail_id)
}

/// Parses the `message/feedback-report` part and recovers our mail id.
pub fn parse_arf(message: &Message<'_>, bounce_prefix: &str) -> Result<ArfReport, ReportError> {
    let part = find_part(message, "message", "feedback-report")
        .ok_or(ReportError::MissingPart("message/feedback-report"))?;
    let text = part_text(&part);
    let groups = parse_groups(&text);
    let fields: Vec<(String, String)> = groups.into_iter().flatten().collect();
    let feedback_type = get(&fields, "feedback-type")
        .ok_or_else(|| ReportError::Invalid("missing Feedback-Type".into()))?
        .to_lowercase();
    let original_mail_from = get(&fields, "original-mail-from").map(|v| unbracket(v).to_owned());
    let (original_message_id, header_mail_id) = original_headers(message, bounce_prefix);
    let mail_id = original_mail_from
        .as_deref()
        .and_then(|a| verp_id(a, bounce_prefix).map(str::to_owned))
        .or(header_mail_id);
    Ok(ArfReport {
        feedback_type,
        user_agent: get(&fields, "user-agent").map(str::to_owned),
        version: get(&fields, "version").map(str::to_owned),
        original_mail_from,
        original_rcpt_to: get(&fields, "original-rcpt-to").map(|v| unbracket(v).to_owned()),
        arrival_date: get(&fields, "arrival-date").map(str::to_owned),
        source_ip: get(&fields, "source-ip").map(str::to_owned),
        reported_domain: get(&fields, "reported-domain").map(str::to_owned),
        original_message_id,
        mail_id,
    })
}
