//! Compact JWS (RFC 7515) with EdDSA (RFC 8037). Hand-rolled on top of
//! ed25519-dalek so there is exactly one algorithm and no `alg` confusion.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::keys::SigningKeys;

const ALG: &str = "EdDSA";
/// Tolerated clock skew for `iat` in the future, seconds.
const IAT_LEEWAY_SECS: i64 = 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub iss: String,
    /// Stable user id (`auth_users.id`).
    pub sub: String,
    pub aud: String,
    pub email: String,
    pub email_verified: bool,
    /// Project slug.
    pub project: String,
    /// `magic_link`, `otp`, `email_verify` or `password_reset`.
    pub purpose: String,
    pub iat: i64,
    pub exp: i64,
    pub jti: String,
}

#[derive(Debug, thiserror::Error)]
pub enum JwtError {
    #[error("malformed token")]
    Malformed,
    #[error("unsupported algorithm")]
    UnsupportedAlg,
    #[error("unknown signing key")]
    UnknownKey,
    #[error("invalid signature")]
    InvalidSignature,
    #[error("token expired")]
    Expired,
    #[error("token not yet valid")]
    NotYetValid,
    #[error("serialization failed: {0}")]
    Serde(#[from] serde_json::Error),
}

#[derive(Serialize, Deserialize)]
struct Header {
    alg: String,
    typ: String,
    kid: String,
}

pub fn sign(keys: &SigningKeys, claims: &Claims) -> Result<String, JwtError> {
    let header = Header {
        alg: ALG.to_string(),
        typ: "JWT".to_string(),
        kid: keys.kid().to_string(),
    };
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims)?)
    );
    let signature = keys.sign(signing_input.as_bytes());
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

/// Verify signature and time claims. Audience is the caller's job because it
/// depends on which project the app belongs to.
pub fn verify(keys: &SigningKeys, token: &str, now: i64) -> Result<Claims, JwtError> {
    let (signing_input, signature_b64) = token.rsplit_once('.').ok_or(JwtError::Malformed)?;
    let (header_b64, payload_b64) = signing_input.split_once('.').ok_or(JwtError::Malformed)?;
    if header_b64.is_empty() || payload_b64.is_empty() || payload_b64.contains('.') {
        return Err(JwtError::Malformed);
    }

    let header: Header = serde_json::from_slice(&decode(header_b64)?)?;
    if header.alg != ALG {
        return Err(JwtError::UnsupportedAlg);
    }
    if header.kid != keys.kid() {
        return Err(JwtError::UnknownKey);
    }

    let signature_bytes = decode(signature_b64)?;
    let signature = Signature::from_slice(&signature_bytes).map_err(|_| JwtError::Malformed)?;
    if !keys.verify(signing_input.as_bytes(), &signature) {
        return Err(JwtError::InvalidSignature);
    }

    let claims: Claims = serde_json::from_slice(&decode(payload_b64)?)?;
    if claims.exp <= now {
        return Err(JwtError::Expired);
    }
    if claims.iat > now + IAT_LEEWAY_SECS {
        return Err(JwtError::NotYetValid);
    }
    Ok(claims)
}

fn decode(part: &str) -> Result<Vec<u8>, JwtError> {
    URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| JwtError::Malformed)
}
