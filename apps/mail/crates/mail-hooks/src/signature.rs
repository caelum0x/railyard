//! Standard Webhooks verification (https://www.standardwebhooks.com/):
//! headers `webhook-id`, `webhook-timestamp`, `webhook-signature`; signed
//! content `{id}.{timestamp}.{body}`; HMAC-SHA256, base64, prefixed `v1,`.
//! Supabase shows the secret as `v1,whsec_<base64>`.

use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::error::{HookError, Result};

const STD: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
const URL_SAFE: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE;

/// The three Standard Webhooks headers as received.
#[derive(Debug, Clone)]
pub struct SignatureHeaders<'a> {
    pub id: &'a str,
    pub timestamp: &'a str,
    pub signature: &'a str,
}

/// Decode `v1,whsec_<b64>` / `whsec_<b64>` / bare base64 into key bytes.
pub fn decode_secret(secret: &str) -> Result<Vec<u8>> {
    let s = secret.trim();
    let s = s.strip_prefix("v1,").unwrap_or(s);
    let s = s.strip_prefix("whsec_").unwrap_or(s);
    STD.decode(s)
        .or_else(|_| URL_SAFE.decode(s))
        .map_err(|_| HookError::Unauthorized("hook secret is not valid base64".into()))
}

/// Generate a new secret in Supabase's display form.
pub fn generate_secret() -> String {
    format!("v1,{}", mail_core::apikey::generate_webhook_secret())
}

/// Compute the `v1,` signature for `id.timestamp.body` with `key`.
pub fn sign(key: &[u8], id: &str, timestamp: &str, body: &[u8]) -> Result<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| HookError::Unauthorized("hook secret is empty".into()))?;
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    Ok(format!("v1,{}", STD.encode(mac.finalize().into_bytes())))
}

/// Verify headers + body against `secret`, rejecting timestamps outside
/// `tolerance_secs` of `now_unix`.
pub fn verify(
    secret: &str,
    headers: &SignatureHeaders<'_>,
    body: &[u8],
    now_unix: i64,
    tolerance_secs: i64,
) -> Result<()> {
    if headers.id.trim().is_empty() {
        return Err(HookError::Unauthorized("missing webhook-id header".into()));
    }
    let ts: i64 = headers
        .timestamp
        .trim()
        .parse()
        .map_err(|_| HookError::Unauthorized("webhook-timestamp is not an integer".into()))?;
    if (now_unix - ts).abs() > tolerance_secs {
        return Err(HookError::Unauthorized(
            "webhook-timestamp is outside the allowed window".into(),
        ));
    }
    let key = decode_secret(secret)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key)
        .map_err(|_| HookError::Unauthorized("hook secret is empty".into()))?;
    mac.update(headers.id.trim().as_bytes());
    mac.update(b".");
    mac.update(headers.timestamp.trim().as_bytes());
    mac.update(b".");
    mac.update(body);

    // Space-separated list; only `v1,` entries count (key rotation support).
    let matched = headers
        .signature
        .split_whitespace()
        .filter_map(|entry| entry.strip_prefix("v1,"))
        .filter_map(|b64| STD.decode(b64).ok())
        .any(|candidate| mac.clone().verify_slice(&candidate).is_ok());
    if matched {
        Ok(())
    } else {
        Err(HookError::Unauthorized("webhook signature does not match".into()))
    }
}
