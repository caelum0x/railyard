//! VERP return paths: `bounces+<email_id>@<bounce domain>`, so an async bounce
//! arriving at the inbound server can be tied back to the email it concerns.

use uuid::Uuid;

/// Local-part prefix of every VERP address.
pub const VERP_PREFIX: &str = "bounces+";

/// Build the MAIL FROM for `email_id`.
pub fn encode_return_path(email_id: Uuid, bounce_domain: &str) -> String {
    format!("{VERP_PREFIX}{email_id}@{bounce_domain}")
}

/// Recover the email id from a VERP address (any domain, case-insensitive
/// prefix). Returns `None` for non-VERP addresses.
pub fn decode_return_path(address: &str) -> Option<Uuid> {
    let addr = address.trim().trim_start_matches('<').trim_end_matches('>');
    let (local, _domain) = addr.rsplit_once('@')?;
    let lower = local.to_ascii_lowercase();
    let id = lower.strip_prefix(VERP_PREFIX)?;
    Uuid::parse_str(id).ok()
}
