//! HMAC-signed tokens for hosted unsubscribe links and open/click tracking,
//! keyed by the instance signing secret.

use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use uuid::Uuid;

const URL_B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The instance-wide signing secret (hex, 32 bytes) loaded at boot.
#[derive(Clone)]
pub struct SigningSecret(Vec<u8>);

impl SigningSecret {
    pub fn from_hex(hex: &str) -> Option<Self> {
        if hex.len() % 2 != 0 {
            return None;
        }
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        Some(Self(bytes))
    }

    /// Truncated (128-bit) HMAC-SHA256. HMAC accepts any key length, so the
    /// error arm cannot trigger; it degrades to an empty tag (never verifies)
    /// rather than panicking.
    fn mac(&self, data: &[u8]) -> Vec<u8> {
        match Hmac::<Sha256>::new_from_slice(&self.0) {
            Ok(mut mac) => {
                mac.update(data);
                mac.finalize().into_bytes()[..16].to_vec()
            }
            Err(_) => Vec::new(),
        }
    }

    fn sign(&self, data: &str) -> String {
        URL_B64.encode(self.mac(data.as_bytes()))
    }

    fn verify(&self, data: &str, sig: &str) -> bool {
        let Ok(given) = URL_B64.decode(sig) else {
            return false;
        };
        let expected = self.mac(data.as_bytes());
        given.len() == expected.len()
            && given
                .iter()
                .zip(&expected)
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    }
}

/// What an unsubscribe token identifies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsubscribeClaim {
    pub email_id: Uuid,
    pub recipient: String,
}

/// `<b64url(email_id:recipient)>.<sig>`
pub fn unsubscribe_token(secret: &SigningSecret, claim: &UnsubscribeClaim) -> String {
    let payload = format!("{}:{}", claim.email_id, claim.recipient);
    let body = URL_B64.encode(payload.as_bytes());
    format!("{body}.{}", secret.sign(&body))
}

pub fn parse_unsubscribe_token(secret: &SigningSecret, token: &str) -> Option<UnsubscribeClaim> {
    let (body, sig) = token.split_once('.')?;
    if !secret.verify(body, sig) {
        return None;
    }
    let payload = String::from_utf8(URL_B64.decode(body).ok()?).ok()?;
    let (id, recipient) = payload.split_once(':')?;
    Some(UnsubscribeClaim {
        email_id: Uuid::parse_str(id).ok()?,
        recipient: recipient.to_string(),
    })
}

/// Signature for an open-tracking pixel URL.
pub fn open_signature(secret: &SigningSecret, email_id: Uuid) -> String {
    secret.sign(&format!("open:{email_id}"))
}

pub fn verify_open(secret: &SigningSecret, email_id: Uuid, sig: &str) -> bool {
    secret.verify(&format!("open:{email_id}"), sig)
}

/// Signature for a click-tracking redirect (binds the email id and the URL).
pub fn click_signature(secret: &SigningSecret, email_id: Uuid, url: &str) -> String {
    secret.sign(&format!("click:{email_id}:{url}"))
}

pub fn verify_click(secret: &SigningSecret, email_id: Uuid, url: &str, sig: &str) -> bool {
    secret.verify(&format!("click:{email_id}:{url}"), sig)
}
