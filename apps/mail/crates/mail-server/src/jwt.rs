//! Verification of mail-auth session JWTs (compact JWS, `alg: EdDSA`,
//! Ed25519) against a JWK Set that comes either from a URL
//! (`AUTH_JWKS_URL`) or from a local key (the mounted mail-auth instance).
//! Audience and issuer are checked here; mapping `sub` to accounts is the
//! caller's job.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::Deserialize;
use serde_json::Value;
use time::OffsetDateTime;

/// Do not re-fetch a remote JWKS more often than this.
const MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const IAT_LEEWAY_SECS: i64 = 60;
const MAX_TOKEN_LEN: usize = 8192;

/// The claims a dashboard session carries.
#[derive(Debug, Clone, Deserialize)]
pub struct SessionClaims {
    pub iss: String,
    /// Stable user id (`auth_users.id`); this is the membership key.
    pub sub: String,
    pub aud: String,
    pub email: String,
    #[serde(default)]
    pub email_verified: bool,
    #[serde(default)]
    pub purpose: String,
    pub iat: i64,
    pub exp: i64,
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
    #[error("audience mismatch")]
    Audience,
    #[error("issuer mismatch")]
    Issuer,
    #[error("this token cannot be used as a session")]
    Purpose,
    #[error("could not load signing keys: {0}")]
    KeySource(String),
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
}

enum Source {
    Static,
    Url(String),
}

/// Verifies session JWTs for one audience.
pub struct JwtVerifier {
    audience: String,
    issuer: Option<String>,
    source: Source,
    keys: RwLock<HashMap<String, VerifyingKey>>,
    last_refresh: RwLock<Option<Instant>>,
    http: reqwest::Client,
}

impl JwtVerifier {
    /// Keys from an in-process JWK Set (the mounted mail-auth router).
    pub fn from_jwks(audience: &str, issuer: Option<&str>, jwks: &Value) -> Result<Self, JwtError> {
        let keys = parse_jwks(jwks)?;
        if keys.is_empty() {
            return Err(JwtError::KeySource("JWKS contains no Ed25519 keys".into()));
        }
        Ok(Self::build(audience, issuer, Source::Static, keys))
    }

    /// Keys fetched from `url` now and refreshed on unknown `kid`.
    pub async fn from_url(
        audience: &str,
        issuer: Option<&str>,
        url: &str,
    ) -> Result<Self, JwtError> {
        let verifier = Self::build(
            audience,
            issuer,
            Source::Url(url.to_string()),
            HashMap::new(),
        );
        verifier.refresh().await?;
        Ok(verifier)
    }

    fn build(
        audience: &str,
        issuer: Option<&str>,
        source: Source,
        keys: HashMap<String, VerifyingKey>,
    ) -> Self {
        Self {
            audience: audience.to_string(),
            issuer: issuer.map(str::to_string),
            source,
            keys: RwLock::new(keys),
            last_refresh: RwLock::new(Some(Instant::now())),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn audience(&self) -> &str {
        &self.audience
    }

    async fn refresh(&self) -> Result<(), JwtError> {
        let Source::Url(url) = &self.source else {
            return Ok(());
        };
        let body: Value = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| JwtError::KeySource(e.to_string()))?
            .error_for_status()
            .map_err(|e| JwtError::KeySource(e.to_string()))?
            .json()
            .await
            .map_err(|e| JwtError::KeySource(e.to_string()))?;
        let fresh = parse_jwks(&body)?;
        if let Ok(mut keys) = self.keys.write() {
            *keys = fresh;
        }
        if let Ok(mut last) = self.last_refresh.write() {
            *last = Some(Instant::now());
        }
        Ok(())
    }

    fn key(&self, kid: &str) -> Option<VerifyingKey> {
        self.keys.read().ok()?.get(kid).copied()
    }

    fn may_refresh(&self) -> bool {
        matches!(self.source, Source::Url(_))
            && self
                .last_refresh
                .read()
                .ok()
                .and_then(|l| *l)
                .is_none_or(|t| t.elapsed() >= MIN_REFRESH_INTERVAL)
    }

    /// Verify signature, time, audience, issuer and purpose.
    pub async fn verify(&self, token: &str) -> Result<SessionClaims, JwtError> {
        let token = token.trim();
        if token.is_empty() || token.len() > MAX_TOKEN_LEN {
            return Err(JwtError::Malformed);
        }
        let (signing_input, signature_b64) = token.rsplit_once('.').ok_or(JwtError::Malformed)?;
        let (header_b64, payload_b64) = signing_input.split_once('.').ok_or(JwtError::Malformed)?;
        if header_b64.is_empty() || payload_b64.is_empty() || payload_b64.contains('.') {
            return Err(JwtError::Malformed);
        }
        let header: Header =
            serde_json::from_slice(&decode(header_b64)?).map_err(|_| JwtError::Malformed)?;
        if header.alg != "EdDSA" {
            return Err(JwtError::UnsupportedAlg);
        }
        let kid = header.kid.ok_or(JwtError::UnknownKey)?;
        let key = match self.key(&kid) {
            Some(k) => k,
            None if self.may_refresh() => {
                self.refresh().await?;
                self.key(&kid).ok_or(JwtError::UnknownKey)?
            }
            None => return Err(JwtError::UnknownKey),
        };
        let signature =
            Signature::from_slice(&decode(signature_b64)?).map_err(|_| JwtError::Malformed)?;
        key.verify(signing_input.as_bytes(), &signature)
            .map_err(|_| JwtError::InvalidSignature)?;

        let claims: SessionClaims =
            serde_json::from_slice(&decode(payload_b64)?).map_err(|_| JwtError::Malformed)?;
        let now = OffsetDateTime::now_utc().unix_timestamp();
        if claims.exp <= now {
            return Err(JwtError::Expired);
        }
        if claims.iat > now + IAT_LEEWAY_SECS {
            return Err(JwtError::NotYetValid);
        }
        if claims.aud != self.audience {
            return Err(JwtError::Audience);
        }
        if self.issuer.as_deref().is_some_and(|iss| iss != claims.iss) {
            return Err(JwtError::Issuer);
        }
        if claims.purpose == "password_reset" {
            return Err(JwtError::Purpose);
        }
        Ok(claims)
    }
}

/// Pull every `OKP`/`Ed25519` key out of a JWK Set, keyed by `kid`.
fn parse_jwks(jwks: &Value) -> Result<HashMap<String, VerifyingKey>, JwtError> {
    let entries = jwks
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| JwtError::KeySource("JWKS has no `keys` array".into()))?;
    let mut out = HashMap::new();
    for jwk in entries {
        let is_ed25519 = jwk.get("kty").and_then(Value::as_str) == Some("OKP")
            && jwk.get("crv").and_then(Value::as_str) == Some("Ed25519");
        let (Some(kid), Some(x), true) = (
            jwk.get("kid").and_then(Value::as_str),
            jwk.get("x").and_then(Value::as_str),
            is_ed25519,
        ) else {
            continue;
        };
        let bytes = URL_SAFE_NO_PAD
            .decode(x)
            .map_err(|_| JwtError::KeySource(format!("key {kid}: `x` is not base64url")))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| JwtError::KeySource(format!("key {kid}: `x` is not 32 bytes")))?;
        let key = VerifyingKey::from_bytes(&arr)
            .map_err(|e| JwtError::KeySource(format!("key {kid}: {e}")))?;
        out.insert(kid.to_string(), key);
    }
    Ok(out)
}

fn decode(part: &str) -> Result<Vec<u8>, JwtError> {
    URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| JwtError::Malformed)
}
