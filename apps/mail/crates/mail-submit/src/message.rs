//! Turn a submitted RFC 5322 message into the `SendRequest` the core
//! pipeline consumes. The envelope decides who receives the message; the
//! headers decide what they see.

use base64::Engine;
use mail_core::enqueue::{AttachmentInput, OneOrMany, SendRequest};
use mail_core::model::Tag;
use mail_parser::{AddressList, HeaderValue, Message, MessageParser};

use crate::error::Reply;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Header fields the core pipeline writes itself (or that must never be
/// forwarded from a submitting client).
const DROPPED_HEADERS: &[&str] = &[
    "from",
    "to",
    "cc",
    "bcc",
    "reply-to",
    "subject",
    "date",
    "message-id",
    "mime-version",
    "content-type",
    "content-transfer-encoding",
    "content-disposition",
    "content-id",
    "dkim-signature",
    "arc-seal",
    "arc-message-signature",
    "arc-authentication-results",
    "authentication-results",
    "return-path",
    "received",
    "list-unsubscribe",
    "list-unsubscribe-post",
    "x-scribase-source",
];

/// The converted message plus the lowercased From domain for policy checks.
pub struct Converted {
    pub request: SendRequest,
    pub from_domain: String,
}

/// Parse and convert. `envelope_rcpts` are the accepted RCPT TO addresses.
pub fn convert(raw: &[u8], envelope_rcpts: &[String]) -> Result<Converted, Reply> {
    let message = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| Reply::message_rejected("Message could not be parsed"))?;

    let from = first_mailbox(message.from())
        .ok_or_else(|| Reply::message_rejected("A From header with one address is required"))?;
    let from_domain = from
        .rsplit_once('@')
        .map(|(_, d)| d.trim_end_matches('>').to_ascii_lowercase())
        .filter(|d| !d.is_empty())
        .ok_or_else(|| Reply::message_rejected("From header address has no domain"))?;

    let (to, cc, bcc) = recipients(&message, envelope_rcpts);
    let subject = message
        .subject()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("(no subject)")
        .to_string();
    let (html, text) = bodies(&message);
    if html.is_none() && text.is_none() {
        return Err(Reply::message_rejected(
            "Message has no text or HTML body",
        ));
    }

    let request = SendRequest {
        from: Some(from),
        to: OneOrMany::Many(to),
        cc: OneOrMany::Many(cc),
        bcc: OneOrMany::Many(bcc),
        reply_to: OneOrMany::Many(mailboxes(message.reply_to())),
        subject: Some(subject),
        html,
        text,
        headers: custom_headers(&message),
        attachments: attachments(&message),
        tags: vec![Tag {
            name: "source".into(),
            value: "smtp".into(),
        }],
        scheduled_at: None,
    };
    Ok(Converted {
        request,
        from_domain,
    })
}

/// `"Name" <addr>` or `addr` for every mailbox in an address header.
fn mailboxes(list: Option<AddressList<'_>>) -> Vec<String> {
    list.map(|l| {
        l.mailboxes()
            .filter_map(|m| {
                let addr = m.address()?.trim();
                if addr.is_empty() {
                    return None;
                }
                Some(match m.name().map(str::trim).filter(|n| !n.is_empty()) {
                    Some(name) => format!("{} <{addr}>", quote_name(name)),
                    None => addr.to_string(),
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

fn first_mailbox(list: Option<AddressList<'_>>) -> Option<String> {
    mailboxes(list).into_iter().next()
}

fn quote_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\\')
        .collect();
    format!("\"{cleaned}\"")
}

fn bare_address(header_mailbox: &str) -> String {
    header_mailbox
        .rsplit_once('<')
        .map(|(_, rest)| rest.trim_end_matches('>'))
        .unwrap_or(header_mailbox)
        .trim()
        .to_ascii_lowercase()
}

/// Split the envelope into To / Cc (header mailboxes that are also envelope
/// recipients, keeping display names) and Bcc (envelope-only recipients).
/// Header-only addresses are not delivered to: the envelope is authoritative.
fn recipients(
    message: &Message<'_>,
    envelope: &[String],
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let env: Vec<String> = envelope.iter().map(|r| r.to_ascii_lowercase()).collect();
    let in_envelope = |hdr: &String| env.contains(&bare_address(hdr));
    let to: Vec<String> = mailboxes(message.to()).into_iter().filter(in_envelope).collect();
    let cc: Vec<String> = mailboxes(message.cc()).into_iter().filter(in_envelope).collect();
    let covered: Vec<String> = to.iter().chain(&cc).map(|h| bare_address(h)).collect();
    let bcc: Vec<String> = envelope
        .iter()
        .filter(|r| !covered.contains(&r.to_ascii_lowercase()))
        .cloned()
        .collect();
    if to.is_empty() {
        // No usable To header: address the envelope recipients directly.
        return (bcc, cc, Vec::new());
    }
    (to, cc, bcc)
}

/// Only genuine `text/html` / `text/plain` parts count; mail-parser's
/// synthesised alternatives are left to the core builder.
fn bodies(message: &Message<'_>) -> (Option<String>, Option<String>) {
    let html = message
        .html_body()
        .find(|p| p.is_content_type("text", "html"))
        .and_then(|p| p.text())
        .map(|c| c.into_owned())
        .filter(|s| !s.trim().is_empty());
    let text = message
        .text_body()
        .find(|p| p.is_content_type("text", "plain") || p.content_type().is_none())
        .and_then(|p| p.text())
        .map(|c| c.into_owned())
        .filter(|s| !s.trim().is_empty());
    (html, text)
}

/// Pass through every header the core pipeline does not own, unfolded.
fn custom_headers(message: &Message<'_>) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    for header in message.headers().iter() {
        let name = header.raw_name().trim();
        if name.is_empty() || DROPPED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        if !name.chars().all(|c| c.is_ascii_graphic() && c != ':') {
            continue;
        }
        let value = match header.value() {
            HeaderValue::Text(t) => t.to_string(),
            _ => String::from_utf8_lossy(header.raw_value()).into_owned(),
        };
        let unfolded = unfold(&value);
        if unfolded.is_empty() || out.contains_key(name) {
            continue;
        }
        out.insert(name.to_string(), serde_json::Value::String(unfolded));
    }
    out
}

fn unfold(value: &str) -> String {
    value
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn attachments(message: &Message<'_>) -> Vec<AttachmentInput> {
    message
        .attachments()
        .filter(|p| !p.is_multipart() && !p.is_message())
        .enumerate()
        .map(|(i, part)| {
            let filename = part
                .attachment_name()
                .map(str::to_string)
                .unwrap_or_else(|| format!("attachment-{}", i + 1));
            let content_type = part.content_type().map(|ct| match ct.subtype() {
                Some(sub) => format!("{}/{sub}", ct.ctype()),
                None => ct.ctype().to_string(),
            });
            AttachmentInput {
                filename: Some(filename),
                content: Some(B64.encode(part.decoded())),
                path: None,
                content_type,
                cid: part
                    .content_id()
                    .map(|c| c.trim_matches(['<', '>']).to_string()),
            }
        })
        .collect()
}
