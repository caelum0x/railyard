//! DKIM (RFC 6376): RSA-2048 key generation and `rsa-sha256` signing with
//! `relaxed/relaxed` canonicalization. Independent implementation from the RFC.

use base64::Engine;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::signature::{SignatureEncoding, Signer};
use rsa::{RsaPrivateKey, RsaPublicKey};
use sha2::{Digest, Sha256};

use crate::error::{CoreError, Result};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Headers we sign when present, in this order (RFC 6376 §5.4 recommendations
/// plus the list-management headers so they cannot be stripped unnoticed).
pub const SIGNED_HEADERS: &[&str] = &[
    "from",
    "to",
    "cc",
    "reply-to",
    "subject",
    "date",
    "message-id",
    "mime-version",
    "content-type",
    "content-transfer-encoding",
    "list-unsubscribe",
    "list-unsubscribe-post",
];

/// A generated DKIM key pair: PKCS#8 PEM private key, base64 SPKI public key.
pub struct DkimKeyPair {
    pub private_key_pem: String,
    pub public_key_b64: String,
}

/// Generate a fresh RSA-2048 key pair.
pub fn generate_keypair() -> Result<DkimKeyPair> {
    let mut rng = rand::thread_rng();
    let private =
        RsaPrivateKey::new(&mut rng, 2048).map_err(|e| CoreError::Crypto(e.to_string()))?;
    let public = RsaPublicKey::from(&private);
    let private_key_pem = private
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|e| CoreError::Crypto(e.to_string()))?
        .to_string();
    let spki = public
        .to_public_key_der()
        .map_err(|e| CoreError::Crypto(e.to_string()))?;
    Ok(DkimKeyPair {
        private_key_pem,
        public_key_b64: B64.encode(spki.as_bytes()),
    })
}

/// Who signs: the `d=` domain, `s=` selector and the private key.
pub struct DkimSigner<'a> {
    pub domain: &'a str,
    pub selector: &'a str,
    pub private_key_pem: &'a str,
}

/// Sign `raw` (a complete RFC 5322 message, CRLF line endings) and return the
/// message with a `DKIM-Signature` header prepended.
pub fn sign_message(signer: &DkimSigner<'_>, raw: &[u8]) -> Result<Vec<u8>> {
    let (headers, body) = split_message(raw);
    let body_hash = B64.encode(Sha256::digest(canonicalize_body_relaxed(body)));
    let present: Vec<&str> = SIGNED_HEADERS
        .iter()
        .copied()
        .filter(|name| find_header(headers, name).is_some())
        .collect();
    let timestamp = time::OffsetDateTime::now_utc().unix_timestamp();
    let unsigned = format!(
        "DKIM-Signature: v=1; a=rsa-sha256; c=relaxed/relaxed; d={}; s={};\r\n\tt={}; h={};\r\n\tbh={};\r\n\tb=",
        signer.domain,
        signer.selector,
        timestamp,
        present.join(":"),
        body_hash
    );

    let mut to_sign = Vec::new();
    for name in &present {
        if let Some(value) = find_header(headers, name) {
            to_sign.extend_from_slice(canonicalize_header_relaxed(name, value).as_bytes());
        }
    }
    let (sig_name, sig_value) = unsigned
        .split_once(':')
        .ok_or_else(|| CoreError::Crypto("malformed DKIM header".into()))?;
    let canonical_sig = canonicalize_header_relaxed(sig_name, sig_value);
    to_sign.extend_from_slice(canonical_sig.trim_end_matches("\r\n").as_bytes());

    let key = RsaPrivateKey::from_pkcs8_pem(signer.private_key_pem)
        .map_err(|e| CoreError::Crypto(format!("invalid DKIM private key: {e}")))?;
    let signing_key = SigningKey::<Sha256>::new(key);
    let signature = signing_key.sign(&to_sign);
    let b = B64.encode(signature.to_bytes());

    let mut out = Vec::with_capacity(raw.len() + unsigned.len() + b.len() + 16);
    out.extend_from_slice(unsigned.as_bytes());
    out.extend_from_slice(fold_b64(&b).as_bytes());
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(raw);
    Ok(out)
}

/// Fold a base64 blob into 72-column continuation lines.
fn fold_b64(b: &str) -> String {
    b.as_bytes()
        .chunks(72)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("\r\n\t")
}

/// Split at the first empty line into (header block, body).
fn split_message(raw: &[u8]) -> (&[u8], &[u8]) {
    match raw.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(i) => (&raw[..i + 2], &raw[i + 4..]),
        None => (raw, &[]),
    }
}

/// Find the last occurrence of header `name` (case-insensitive) and return its
/// raw (possibly folded) value.
fn find_header<'a>(headers: &'a [u8], name: &str) -> Option<&'a str> {
    let text = std::str::from_utf8(headers).ok()?;
    let mut found: Option<&str> = None;
    let mut start = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let line_end = text[i..].find("\r\n").map(|p| i + p).unwrap_or(bytes.len());
        let next = line_end + 2;
        let continues = next < bytes.len() && (bytes[next] == b' ' || bytes[next] == b'\t');
        if !continues {
            let field = &text[start..line_end];
            if let Some((n, v)) = field.split_once(':') {
                if n.trim().eq_ignore_ascii_case(name) {
                    found = Some(v);
                }
            }
            start = next;
        }
        i = next;
    }
    found
}

/// RFC 6376 §3.4.2 relaxed header canonicalization.
pub fn canonicalize_header_relaxed(name: &str, value: &str) -> String {
    let unfolded = value.replace("\r\n", "");
    let compressed = compress_wsp(&unfolded);
    format!(
        "{}:{}\r\n",
        name.trim().to_ascii_lowercase(),
        compressed.trim()
    )
}

/// RFC 6376 §3.4.4 relaxed body canonicalization.
pub fn canonicalize_body_relaxed(body: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(body);
    let mut lines: Vec<String> = text
        .split("\r\n")
        .map(|line| compress_wsp(line).trim_end().to_string())
        .collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out.into_bytes()
}

fn compress_wsp(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for c in s.chars() {
        if c == ' ' || c == '\t' {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out
}
