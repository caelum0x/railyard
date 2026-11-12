//! SASL PLAIN (RFC 4616) and LOGIN decoding. Both are only ever accepted
//! over TLS; the session enforces that before calling in here.

use base64::Engine;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Decoded credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

/// Decode one base64 SASL line into UTF-8.
pub fn decode_b64(line: &str) -> Option<String> {
    let bytes = B64.decode(line.trim()).ok()?;
    String::from_utf8(bytes).ok()
}

/// Encode a LOGIN challenge (`Username:` / `Password:`).
pub fn challenge(prompt: &str) -> String {
    B64.encode(prompt.as_bytes())
}

/// Parse a PLAIN initial response: `[authzid] NUL authcid NUL passwd`.
pub fn parse_plain(b64: &str) -> Option<Credentials> {
    let decoded = decode_b64(b64)?;
    let mut parts = decoded.split('\0');
    let _authzid = parts.next()?;
    let username = parts.next()?.to_string();
    let password = parts.next()?.to_string();
    if parts.next().is_some() || username.is_empty() || password.is_empty() {
        return None;
    }
    Some(Credentials { username, password })
}

/// Does the presented username match one we accept (case-insensitive)?
pub fn username_accepted(username: &str, accepted: &[&str]) -> bool {
    accepted
        .iter()
        .any(|u| u.eq_ignore_ascii_case(username.trim()))
}
