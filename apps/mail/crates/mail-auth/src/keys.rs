//! Ed25519 signing key: load from `AUTH_SIGNING_KEY`, or generate in dev.

use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const SIGNING_KEY_ENV: &str = "AUTH_SIGNING_KEY";

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("{SIGNING_KEY_ENV} must be a 32-byte Ed25519 seed as base64url or hex")]
    Malformed,
    #[error("{SIGNING_KEY_ENV} is required when AUTH_ENV=production")]
    MissingInProduction,
}

pub struct SigningKeys {
    signing: SigningKey,
    verifying: VerifyingKey,
    kid: String,
}

impl std::fmt::Debug for SigningKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningKeys")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

impl SigningKeys {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        let signing = SigningKey::from_bytes(&seed);
        let verifying = signing.verifying_key();
        let digest = Sha256::digest(verifying.as_bytes());
        let kid = URL_SAFE_NO_PAD.encode(&digest[..8]);
        Self {
            signing,
            verifying,
            kid,
        }
    }

    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        rand::rng().fill_bytes(&mut seed);
        Self::from_seed(seed)
    }

    /// Accepts base64url (no padding), standard base64, or hex. 64 hex
    /// characters are tried as hex first: they are also valid standard base64
    /// (48 bytes), which would otherwise shadow the hex reading.
    pub fn parse(encoded: &str) -> Result<Self, KeyError> {
        let trimmed = encoded.trim();
        let bytes = decode_hex(trimmed)
            .or_else(|_| URL_SAFE_NO_PAD.decode(trimmed).map_err(|_| ()))
            .or_else(|_| STANDARD.decode(trimmed).map_err(|_| ()))
            .map_err(|_| KeyError::Malformed)?;
        let seed: [u8; 32] = bytes.try_into().map_err(|_| KeyError::Malformed)?;
        Ok(Self::from_seed(seed))
    }

    /// Load from the environment. In dev a missing key is generated and
    /// logged as a warning; in production it is an error.
    pub fn from_env_or_generate(is_production: bool) -> Result<Self, KeyError> {
        match std::env::var(SIGNING_KEY_ENV) {
            Ok(value) if !value.trim().is_empty() => Self::parse(&value),
            _ if is_production => Err(KeyError::MissingInProduction),
            _ => {
                let keys = Self::generate();
                tracing::warn!(
                    kid = %keys.kid,
                    "{SIGNING_KEY_ENV} not set; generated a throwaway key. Tokens will not survive a restart. \
                     Set {SIGNING_KEY_ENV}={} to keep it.",
                    keys.export_seed()
                );
                Ok(keys)
            }
        }
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    pub fn sign(&self, message: &[u8]) -> Signature {
        self.signing.sign(message)
    }

    pub fn verify(&self, message: &[u8], signature: &Signature) -> bool {
        self.verifying.verify(message, signature).is_ok()
    }

    /// Base64url seed suitable for `AUTH_SIGNING_KEY`.
    pub fn export_seed(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.signing.to_bytes())
    }

    /// RFC 7517 / RFC 8037 JWK Set with the single public key.
    pub fn jwks(&self) -> Value {
        json!({
            "keys": [{
                "kty": "OKP",
                "crv": "Ed25519",
                "alg": "EdDSA",
                "use": "sig",
                "kid": self.kid,
                "x": URL_SAFE_NO_PAD.encode(self.verifying.as_bytes()),
            }]
        })
    }
}

fn decode_hex(s: &str) -> Result<Vec<u8>, ()> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| ()))
        .collect()
}
