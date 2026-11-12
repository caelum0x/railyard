//! Timestamp formatting/parsing in the shapes the Resend-compatible API uses.

use time::format_description::well_known::{Rfc2822, Rfc3339};
use time::macros::format_description;
use time::OffsetDateTime;

use crate::error::{CoreError, Result};

/// Resend-style timestamp: `2026-04-03 22:13:42.674981+00` (always UTC).
pub fn resend_ts(t: OffsetDateTime) -> String {
    let fmt = format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second].[subsecond digits:6]+00"
    );
    t.to_offset(time::UtcOffset::UTC)
        .format(&fmt)
        .unwrap_or_else(|_| t.unix_timestamp().to_string())
}

/// RFC 3339 with `Z`, used in webhook payloads.
pub fn rfc3339(t: OffsetDateTime) -> String {
    t.to_offset(time::UtcOffset::UTC)
        .format(&Rfc3339)
        .unwrap_or_else(|_| t.unix_timestamp().to_string())
}

/// RFC 5322 `Date:` header value.
pub fn rfc2822(t: OffsetDateTime) -> String {
    t.to_offset(time::UtcOffset::UTC)
        .format(&Rfc2822)
        .unwrap_or_else(|_| t.unix_timestamp().to_string())
}

/// `Date:` header value for right now (for callers that do not depend on `time`).
pub fn now_rfc2822() -> String {
    rfc2822(OffsetDateTime::now_utc())
}

/// Parse an ISO 8601 / RFC 3339 `scheduled_at` value. Natural-language
/// values ("in 1 min") are rejected with a clear message.
pub fn parse_scheduled_at(raw: &str) -> Result<OffsetDateTime> {
    let value = raw.trim();
    OffsetDateTime::parse(value, &Rfc3339).map_err(|_| {
        CoreError::validation(
            "`scheduled_at` must be an ISO 8601 timestamp, e.g. 2026-11-13T10:00:00Z",
        )
    })
}
