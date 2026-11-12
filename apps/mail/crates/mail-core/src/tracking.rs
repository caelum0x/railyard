//! Optional open/click tracking: rewrite `href` links through our redirect and
//! append a 1x1 pixel. Enabled per domain.

use uuid::Uuid;

use crate::tokens::{click_signature, open_signature, SigningSecret};

/// Percent-encode a URL for use as a query value.
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Rewrite every `href="http..."` / `href='http...'` to a tracked redirect.
pub fn rewrite_links(html: &str, base_url: &str, email_id: Uuid, secret: &SigningSecret) -> String {
    let mut out = String::with_capacity(html.len() + 256);
    let mut rest = html;
    while let Some(pos) = rest.find("href=") {
        let (before, after) = rest.split_at(pos + 5);
        out.push_str(before);
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            rest = after;
            continue;
        };
        let body = &after[1..];
        let Some(end) = body.find(quote) else {
            rest = after;
            continue;
        };
        let url = &body[..end];
        if url.starts_with("http://") || url.starts_with("https://") {
            let sig = click_signature(secret, email_id, url);
            out.push(quote);
            out.push_str(&format!(
                "{base_url}/track/click/{email_id}?u={}&s={sig}",
                url_encode(url)
            ));
            out.push(quote);
        } else {
            out.push(quote);
            out.push_str(url);
            out.push(quote);
        }
        rest = &body[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Append the open pixel just before `</body>` (or at the end).
pub fn append_open_pixel(
    html: &str,
    base_url: &str,
    email_id: Uuid,
    secret: &SigningSecret,
) -> String {
    let sig = open_signature(secret, email_id);
    let pixel = format!(
        "<img src=\"{base_url}/track/open/{email_id}/{sig}.gif\" alt=\"\" width=\"1\" height=\"1\" style=\"display:none\">"
    );
    match html.to_ascii_lowercase().rfind("</body>") {
        Some(i) => format!("{}{pixel}{}", &html[..i], &html[i..]),
        None => format!("{html}{pixel}"),
    }
}

/// A 1x1 transparent GIF.
pub const PIXEL_GIF: &[u8] = &[
    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
];
