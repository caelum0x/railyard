//! OCI request signing (draft-cavage-http-signatures, `rsa-sha256`).
//!
//! Signed headers: `date (request-target) host` for bodiless methods, plus
//! `content-length content-type x-content-sha256` when a body is sent (the
//! body hash is required even for an empty body). Clock skew over 5 minutes
//! is rejected by OCI with 401.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::{DateTime, Utc};
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer as _};
use rsa::RsaPrivateKey;
use sha2::{Digest, Sha256};

use crate::config::OciConfig;
use crate::error::OciError;

/// Headers to attach to one signed request.
#[derive(Debug, Clone)]
pub struct SignedHeaders {
    pub date: String,
    pub authorization: String,
    /// Present only for requests with a body.
    pub content_sha256: Option<String>,
    pub content_length: Option<usize>,
}

pub struct Signer {
    key: SigningKey<Sha256>,
    key_id: String,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer")
            .field("key_id", &self.key_id)
            .finish()
    }
}

/// Keeps only the `-----BEGIN … END-----` block: OCI's console appends an
/// `OCI_API_KEY` marker after the END line, which strict PEM parsers reject.
fn pem_block(pem: &str) -> Result<String, OciError> {
    let lines: Vec<&str> = pem.lines().map(str::trim_end).collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("-----BEGIN"))
        .ok_or_else(|| OciError::Key("no PEM BEGIN boundary".into()))?;
    let end = lines
        .iter()
        .position(|l| l.starts_with("-----END"))
        .ok_or_else(|| OciError::Key("no PEM END boundary".into()))?;
    if end <= start {
        return Err(OciError::Key("PEM END boundary precedes BEGIN".into()));
    }
    let mut out = lines[start..=end].join("\n");
    out.push('\n');
    Ok(out)
}

fn parse_key(pem: &str) -> Result<RsaPrivateKey, OciError> {
    let block = pem_block(pem)?;
    RsaPrivateKey::from_pkcs8_pem(&block)
        .or_else(|_| RsaPrivateKey::from_pkcs1_pem(&block))
        .map_err(|e| OciError::Key(format!("unreadable RSA private key: {e}")))
}

/// `Thu, 05 Jan 2014 21:31:40 GMT`
pub fn http_date(now: DateTime<Utc>) -> String {
    now.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

impl Signer {
    pub fn new(cfg: &OciConfig) -> Result<Self, OciError> {
        let key = parse_key(&cfg.key_pem)?;
        Ok(Signer {
            key: SigningKey::<Sha256>::new(key),
            key_id: cfg.key_id(),
        })
    }

    /// Signs `method path_and_query` against `host`. `body` is `Some` for
    /// POST/PUT/PATCH (empty slice allowed) and `None` otherwise.
    pub fn sign(
        &self,
        method: &str,
        host: &str,
        path_and_query: &str,
        body: Option<&[u8]>,
        now: DateTime<Utc>,
    ) -> Result<SignedHeaders, OciError> {
        let method_lc = method.to_ascii_lowercase();
        let date = http_date(now);
        let mut names = vec!["date", "(request-target)", "host"];
        let mut lines = vec![
            format!("date: {date}"),
            format!("(request-target): {method_lc} {path_and_query}"),
            format!("host: {host}"),
        ];
        let mut content_sha256 = None;
        let mut content_length = None;
        if let Some(bytes) = body {
            let digest = B64.encode(Sha256::digest(bytes));
            names.extend(["content-length", "content-type", "x-content-sha256"]);
            lines.push(format!("content-length: {}", bytes.len()));
            lines.push("content-type: application/json".to_owned());
            lines.push(format!("x-content-sha256: {digest}"));
            content_length = Some(bytes.len());
            content_sha256 = Some(digest);
        }
        let signing_string = lines.join("\n");
        let signature = B64.encode(self.key.sign(signing_string.as_bytes()).to_bytes());
        let authorization = format!(
            "Signature version=\"1\",keyId=\"{}\",algorithm=\"rsa-sha256\",headers=\"{}\",signature=\"{}\"",
            self.key_id,
            names.join(" "),
            signature
        );
        Ok(SignedHeaders {
            date,
            authorization,
            content_sha256,
            content_length,
        })
    }
}
