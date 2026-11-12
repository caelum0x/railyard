//! Prepare a submitted RFC 5322 message for `mail_core::enqueue_raw`: the
//! bytes go out verbatim (the worker only adds our DKIM signature), so the
//! only edits made here are the ones a submission server must make: drop
//! trace/authentication headers a client has no business asserting, drop
//! `Bcc:`, and add `Date:` / `Message-ID:` when the client left them out
//! (RFC 6409 §8.1–8.2). The envelope decides who receives the message.

use mail_core::address::Mailbox;
use mail_core::raw::parse_headers;
use mail_core::timefmt::now_rfc2822;

use crate::error::Reply;

/// Header fields removed from every submitted message.
const DROPPED_HEADERS: &[&str] = &[
    "bcc",
    "return-path",
    "received",
    "delivered-to",
    "x-original-to",
    "dkim-signature",
    "arc-seal",
    "arc-message-signature",
    "arc-authentication-results",
    "authentication-results",
    "x-scribase-source",
];

/// The sanitized message plus the lowercased `From:` domain for policy checks.
pub struct Prepared {
    pub raw: Vec<u8>,
    pub from_domain: String,
}

/// Byte offset where the body starts (after the blank line), and the length
/// of that separator, or `None` when the message has no body.
fn split_body(raw: &[u8]) -> (usize, usize) {
    if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        return (i + 2, 2);
    }
    if let Some(i) = raw.windows(2).position(|w| w == b"\n\n") {
        return (i + 1, 1);
    }
    (raw.len(), 0)
}

/// Group the raw header block into logical fields (first line + folded
/// continuation lines), keeping every byte of each field.
fn logical_fields(block: &[u8]) -> Vec<&[u8]> {
    let mut fields: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    let mut pos = 0;
    while pos < block.len() {
        let end = block[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| pos + i + 1)
            .unwrap_or(block.len());
        let continuation = matches!(block[pos], b' ' | b'\t');
        if continuation && !fields.is_empty() {
            if let Some(last) = fields.last_mut() {
                last.1 = end;
            }
        } else {
            if pos > start {
                // Should not happen (every byte belongs to a field), kept for safety.
                fields.push((start, pos));
            }
            fields.push((pos, end));
            start = end;
        }
        pos = end;
    }
    fields.into_iter().map(|(s, e)| &block[s..e]).collect()
}

fn field_name(field: &[u8]) -> Option<String> {
    let colon = field.iter().position(|&b| b == b':')?;
    let name = std::str::from_utf8(&field[..colon]).ok()?.trim();
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

/// Sanitize and complete the message. `envelope_rcpts` is only used to make
/// sure there is something to deliver to; `hostname` names the
/// `Message-ID` we add when the client sent none.
pub fn prepare(raw: &[u8], envelope_rcpts: &[String]) -> Result<Prepared, Reply> {
    if envelope_rcpts.is_empty() {
        return Err(Reply::bad_sequence("RCPT TO required first"));
    }
    let headers = parse_headers(raw).map_err(|e| Reply::message_rejected(&e.to_string()))?;
    let get = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let from_raw = get("From")
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| Reply::message_rejected("A From header with one address is required"))?;
    let from = Mailbox::parse(from_raw)
        .map_err(|_| Reply::message_rejected("From header address could not be parsed"))?;
    let from_domain = from.domain().to_ascii_lowercase();
    if from_domain.is_empty() {
        return Err(Reply::message_rejected("From header address has no domain"));
    }

    let (body_start, sep_len) = split_body(raw);
    let header_block = &raw[..body_start.saturating_sub(sep_len)];
    let body = &raw[body_start..];
    let eol: &[u8] = if header_block.contains(&b'\r') { b"\r\n" } else { b"\n" };

    let mut out: Vec<u8> = Vec::with_capacity(raw.len() + 128);
    if get("Date").is_none() {
        out.extend_from_slice(format!("Date: {}", now_rfc2822()).as_bytes());
        out.extend_from_slice(eol);
    }
    if get("Message-ID").is_none() {
        out.extend_from_slice(
            format!("Message-ID: <{}@{from_domain}>", uuid::Uuid::new_v4()).as_bytes(),
        );
        out.extend_from_slice(eol);
    }
    for field in logical_fields(header_block) {
        let dropped = field_name(field).is_some_and(|n| DROPPED_HEADERS.contains(&n.as_str()));
        if !dropped {
            out.extend_from_slice(field);
        }
    }
    if !out.ends_with(b"\n") {
        out.extend_from_slice(eol);
    }
    out.extend_from_slice(eol);
    out.extend_from_slice(body);
    Ok(Prepared {
        raw: out,
        from_domain,
    })
}
