//! API key material: `sk_` (live) or `sk_test_` (test mode) + 32 random bytes
//! (base64url), stored only as a SHA-256 hex digest and shown to the caller
//! once.

use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};

/// Prefix every Scribase Mail key carries.
pub const KEY_PREFIX: &str = "sk_";
/// Prefix of test-mode keys (`sk_test_...`): sends are simulated.
pub const TEST_KEY_PREFIX: &str = "sk_test_";

/// A freshly generated key: the plaintext (shown once) and what we store.
#[derive(Debug, Clone)]
pub struct GeneratedKey {
    pub token: String,
    pub hash: String,
    /// Leading characters kept so a key can be recognized in lists.
    pub prefix: String,
    pub is_test: bool,
}

/// Generate a new live key.
pub fn generate() -> GeneratedKey {
    generate_with(false)
}

/// Generate a live or test key.
pub fn generate_with(is_test: bool) -> GeneratedKey {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let prefix = if is_test { TEST_KEY_PREFIX } else { KEY_PREFIX };
    let token = format!(
        "{prefix}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    );
    let shown = prefix.len() + 7;
    GeneratedKey {
        hash: hash_token(&token),
        prefix: token.chars().take(shown).collect(),
        token,
        is_test,
    }
}

/// Whether a presented token has the test-mode prefix.
pub fn is_test_token(token: &str) -> bool {
    token.starts_with(TEST_KEY_PREFIX)
}

/// SHA-256 hex of a presented token.
pub fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Generate a webhook signing secret: `whsec_` + base64(24 random bytes).
pub fn generate_webhook_secret() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// 32 random bytes as hex, used for the instance signing secret.
pub fn random_hex_32() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A URL-safe random secret for invitation links (32 bytes, base64url).
pub fn random_url_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}
