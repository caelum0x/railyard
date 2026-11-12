//! Request authentication for the HTTPS ingest.
//!
//! Signing string (what the Worker and we both compute):
//!
//! ```text
//! v1 \n <unix seconds> \n <envelope from> \n <envelope to> \n <sha256 hex of body>
//! ```
//!
//! `X-Scribase-Signature: v1=<hex HMAC-SHA256(secret, signing string)>`.
//! Verification is constant-time; the timestamp must be within `max_skew`
//! of now; a signature seen once is refused again for `replay_window`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub const HEADER_TIMESTAMP: &str = "x-scribase-timestamp";
pub const HEADER_FROM: &str = "x-scribase-envelope-from";
pub const HEADER_TO: &str = "x-scribase-envelope-to";
pub const HEADER_SIGNATURE: &str = "x-scribase-signature";
/// Optional: the IP that handed the message to Cloudflare, when the Worker
/// can extract it. Enables SPF; otherwise SPF is reported as `none`.
pub const HEADER_REMOTE_IP: &str = "x-scribase-remote-ip";

#[derive(Debug, PartialEq, Eq)]
pub enum AuthFailure {
    MissingHeader(&'static str),
    BadTimestamp,
    StaleTimestamp { skew_secs: i64 },
    BadSignatureFormat,
    SignatureMismatch,
    Replayed,
}

impl AuthFailure {
    pub fn reason(&self) -> String {
        match self {
            AuthFailure::MissingHeader(h) => format!("missing header {h}"),
            AuthFailure::BadTimestamp => "timestamp is not unix seconds".into(),
            AuthFailure::StaleTimestamp { skew_secs } => format!("timestamp is {skew_secs}s from now"),
            AuthFailure::BadSignatureFormat => "signature must be v1=<hex>".into(),
            AuthFailure::SignatureMismatch => "signature mismatch".into(),
            AuthFailure::Replayed => "signature already used".into(),
        }
    }
}

pub fn body_sha256_hex(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

pub fn signing_string(timestamp: &str, from: &str, to: &str, body_sha256_hex: &str) -> String {
    format!("v1\n{timestamp}\n{from}\n{to}\n{body_sha256_hex}")
}

/// Produces the header value for a request (used by the local feeder).
pub fn sign(secret: &str, timestamp: &str, from: &str, to: &str, body: &[u8]) -> Result<String, String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).map_err(|e| e.to_string())?;
    mac.update(signing_string(timestamp, from, to, &body_sha256_hex(body)).as_bytes());
    Ok(format!("v1={}", hex::encode(mac.finalize().into_bytes())))
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Remembers recently accepted signatures.
#[derive(Default)]
pub struct ReplayCache {
    seen: Mutex<HashMap<String, Instant>>,
}

impl ReplayCache {
    /// Returns `false` when `sig` was already accepted within `window`.
    pub fn first_use(&self, sig: &str, window: Duration) -> bool {
        let mut map = match self.seen.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        let now = Instant::now();
        map.retain(|_, t| now.duration_since(*t) < window);
        if map.contains_key(sig) {
            return false;
        }
        map.insert(sig.to_owned(), now);
        true
    }
}

pub struct Verifier<'a> {
    pub secret: &'a str,
    pub max_skew: Duration,
    pub replay_window: Duration,
    pub replays: &'a ReplayCache,
}

impl Verifier<'_> {
    pub fn verify(&self, timestamp: &str, from: &str, to: &str, signature: &str, body: &[u8]) -> Result<(), AuthFailure> {
        let ts: i64 = timestamp.trim().parse().map_err(|_| AuthFailure::BadTimestamp)?;
        let skew = now_unix() - ts;
        if skew.unsigned_abs() > self.max_skew.as_secs() {
            return Err(AuthFailure::StaleTimestamp { skew_secs: skew });
        }
        let hex_sig = signature
            .trim()
            .strip_prefix("v1=")
            .ok_or(AuthFailure::BadSignatureFormat)?;
        let expected = hex::decode(hex_sig).map_err(|_| AuthFailure::BadSignatureFormat)?;
        let mut mac = HmacSha256::new_from_slice(self.secret.as_bytes()).map_err(|_| AuthFailure::SignatureMismatch)?;
        mac.update(signing_string(timestamp.trim(), from, to, &body_sha256_hex(body)).as_bytes());
        mac.verify_slice(&expected).map_err(|_| AuthFailure::SignatureMismatch)?;
        if !self.replays.first_use(hex_sig, self.replay_window) {
            return Err(AuthFailure::Replayed);
        }
        Ok(())
    }
}
