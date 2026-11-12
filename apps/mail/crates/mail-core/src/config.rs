//! Core configuration shared by the enqueue path, the workers and the
//! record generator. The server builds it from the environment.

/// Settings the domain logic needs. Everything here is plain data so the
/// server can construct it from env and the workers can clone it freely.
#[derive(Clone, Debug)]
pub struct CoreConfig {
    /// External base URL (no trailing slash), used for unsubscribe and
    /// tracking links, e.g. `https://mail.scribase.com`.
    pub public_base_url: String,
    /// Domain for VERP return paths (`bounces+<id>@<domain>`). When `None`
    /// the sender domain's return-path subdomain is used instead.
    pub bounce_domain: Option<String>,
    /// DKIM selector published under `<selector>._domainkey.<domain>`.
    pub dkim_selector: String,
    /// The SPF TXT value customers publish on their return-path subdomain.
    pub spf_value: String,
    /// Optional MX host customers point their return-path subdomain at
    /// (where our inbound server receives bounces).
    pub return_path_mx: Option<String>,
    /// Dev only: treat every registered domain as verified so local sends
    /// work without real DNS.
    pub trust_unverified_domains: bool,
    /// Dev only: allow webhook endpoints on loopback / private addresses.
    pub allow_private_webhooks: bool,
    /// Whether the transport is the final hop (direct-to-MX). When true a
    /// 250 means `delivered`; through a relay it only means `sent`.
    pub transport_is_final_hop: bool,
}

impl CoreConfig {
    /// Maximum delivery attempts before an email is marked `failed`.
    pub const MAX_SEND_ATTEMPTS: i32 = 8;
    /// Maximum webhook delivery attempts before giving up.
    pub const MAX_WEBHOOK_ATTEMPTS: i32 = 8;
    /// Recipients allowed in `to` (Resend parity).
    pub const MAX_RECIPIENTS: usize = 50;
    /// Emails allowed in one batch call (Resend parity).
    pub const MAX_BATCH: usize = 100;
    /// Attachment budget per email, after base64 (Resend parity: 40 MB).
    pub const MAX_ATTACHMENT_BYTES: usize = 40 * 1024 * 1024;
    /// How far ahead a send may be scheduled.
    pub const MAX_SCHEDULE_AHEAD_SECS: i64 = 30 * 24 * 3600;
}

/// Exponential backoff for send retries: 1m, 2m, 4m, ... capped at 4h.
pub fn send_backoff_secs(attempt: i32) -> i64 {
    let shift = attempt.clamp(0, 8) as u32;
    (60i64 << shift).min(4 * 3600)
}

/// Backoff for webhook retries: 5s, 30s, 2m, 10m, 30m, 2h, 8h, 8h.
pub fn webhook_backoff_secs(attempt: i32) -> i64 {
    const TABLE: [i64; 8] = [5, 30, 120, 600, 1800, 7200, 28800, 28800];
    let idx = attempt.clamp(0, 7) as usize;
    TABLE[idx]
}
