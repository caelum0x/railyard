//! RFC 5322 / MIME message assembly. Produces CRLF-terminated bytes that are
//! then DKIM-signed as-is, so everything here is deterministic.

use base64::Engine;

use crate::model::Attachment;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Inputs for one rendered message (one recipient copy).
pub struct MessageParts<'a> {
    pub from: &'a str,
    pub to: &'a [String],
    pub cc: &'a [String],
    pub reply_to: &'a [String],
    pub subject: &'a str,
    pub date: &'a str,
    pub message_id: &'a str,
    pub html: Option<&'a str>,
    pub text: Option<&'a str>,
    pub attachments: &'a [Attachment],
    /// Validated custom headers (already checked for CR/LF and reserved names).
    pub custom_headers: &'a [(String, String)],
    pub list_unsubscribe: Option<&'a str>,
}

/// Build the raw message bytes.
pub fn build_message(p: &MessageParts<'_>, boundary_seed: &str) -> Vec<u8> {
    let mut h = String::new();
    push_header(&mut h, "From", p.from);
    push_header(&mut h, "To", &p.to.join(", "));
    if !p.cc.is_empty() {
        push_header(&mut h, "Cc", &p.cc.join(", "));
    }
    if !p.reply_to.is_empty() {
        push_header(&mut h, "Reply-To", &p.reply_to.join(", "));
    }
    push_header(&mut h, "Subject", &encode_header_value(p.subject));
    push_header(&mut h, "Date", p.date);
    push_header(&mut h, "Message-ID", p.message_id);
    push_header(&mut h, "MIME-Version", "1.0");
    for (name, value) in p.custom_headers {
        push_header(&mut h, name, &encode_header_value(value));
    }
    if let Some(url) = p.list_unsubscribe {
        push_header(&mut h, "List-Unsubscribe", &format!("<{url}>"));
        push_header(
            &mut h,
            "List-Unsubscribe-Post",
            "List-Unsubscribe=One-Click",
        );
    }

    let body = render_body(p, boundary_seed);
    h.push_str(&body.headers);
    h.push_str("\r\n");
    let mut out = h.into_bytes();
    out.extend_from_slice(&body.bytes);
    out
}

struct Rendered {
    headers: String,
    bytes: Vec<u8>,
}

fn render_body(p: &MessageParts<'_>, seed: &str) -> Rendered {
    let alt = render_alternative(p.text, p.html, &format!("alt-{seed}"));
    if p.attachments.is_empty() {
        return alt;
    }
    let boundary = format!("mixed-{seed}");
    let mut bytes = Vec::new();
    push_part(&mut bytes, &boundary, &alt.headers, &alt.bytes);
    for att in p.attachments {
        let ctype = att
            .content_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        let disposition = if att.cid.is_some() {
            "inline"
        } else {
            "attachment"
        };
        let mut headers = format!(
            "Content-Type: {ctype}; name=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: {disposition}; filename=\"{name}\"\r\n",
            name = sanitize_filename(&att.filename)
        );
        if let Some(cid) = &att.cid {
            headers.push_str(&format!("Content-ID: <{cid}>\r\n"));
        }
        push_part(
            &mut bytes,
            &boundary,
            &headers,
            wrap76(att.content.trim()).as_bytes(),
        );
    }
    bytes.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Rendered {
        headers: format!("Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n"),
        bytes,
    }
}

fn render_alternative(text: Option<&str>, html: Option<&str>, boundary: &str) -> Rendered {
    let text_part = text
        .map(|t| t.to_string())
        .or_else(|| html.map(html_to_text));
    match (text_part, html) {
        (Some(t), Some(h)) => {
            let mut bytes = Vec::new();
            push_part(
                &mut bytes,
                boundary,
                &text_headers("text/plain"),
                b64_body(&t).as_bytes(),
            );
            push_part(
                &mut bytes,
                boundary,
                &text_headers("text/html"),
                b64_body(h).as_bytes(),
            );
            bytes.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            Rendered {
                headers: format!(
                    "Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n"
                ),
                bytes,
            }
        }
        (Some(t), None) => Rendered {
            headers: text_headers("text/plain"),
            bytes: b64_body(&t).into_bytes(),
        },
        (None, Some(h)) => Rendered {
            headers: text_headers("text/html"),
            bytes: b64_body(h).into_bytes(),
        },
        (None, None) => Rendered {
            headers: text_headers("text/plain"),
            bytes: Vec::new(),
        },
    }
}

fn text_headers(ctype: &str) -> String {
    format!("Content-Type: {ctype}; charset=\"utf-8\"\r\nContent-Transfer-Encoding: base64\r\n")
}

fn push_part(out: &mut Vec<u8>, boundary: &str, headers: &str, body: &[u8]) {
    out.extend_from_slice(format!("--{boundary}\r\n{headers}\r\n").as_bytes());
    out.extend_from_slice(body);
    if !body.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
}

fn push_header(out: &mut String, name: &str, value: &str) {
    out.push_str(name);
    out.push_str(": ");
    out.push_str(value);
    out.push_str("\r\n");
}

/// Base64 a UTF-8 body, 76 columns per line.
fn b64_body(s: &str) -> String {
    wrap76(&B64.encode(s.as_bytes()))
}

fn wrap76(b64: &str) -> String {
    let compact: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let mut out = String::with_capacity(compact.len() + compact.len() / 38);
    for chunk in compact.as_bytes().chunks(76) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push_str("\r\n");
    }
    out
}

/// RFC 2047 encoded-word for a non-ASCII header value.
pub fn encode_word(s: &str) -> String {
    format!("=?UTF-8?B?{}?=", B64.encode(s.as_bytes()))
}

/// Pass ASCII header values through; encode anything else.
pub fn encode_header_value(s: &str) -> String {
    if s.is_ascii() {
        s.to_string()
    } else {
        encode_word(s)
    }
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\\')
        .collect()
}

/// A plain-text rendering of HTML for the `text/plain` alternative when the
/// caller supplied only `html`: tags stripped, block elements become newlines,
/// a few common entities decoded.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    let mut skip_depth = 0usize;
    for c in html.chars() {
        match (in_tag, c) {
            (false, '<') => {
                in_tag = true;
                tag.clear();
            }
            (true, '>') => {
                in_tag = false;
                let name: String = tag
                    .trim_start_matches('/')
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_ascii_lowercase();
                let closing = tag.starts_with('/');
                if matches!(name.as_str(), "style" | "script" | "head") {
                    if closing {
                        skip_depth = skip_depth.saturating_sub(1);
                    } else {
                        skip_depth += 1;
                    }
                } else if matches!(
                    name.as_str(),
                    "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4"
                ) {
                    out.push('\n');
                }
            }
            (true, _) => tag.push(c),
            (false, _) if skip_depth == 0 => out.push(c),
            _ => {}
        }
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    decoded
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
