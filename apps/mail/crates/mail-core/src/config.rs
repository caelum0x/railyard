//! Core configuration shared by the enqueue path, the workers and the
//! record generator. The server builds it from the environment.

use serde::{Deserialize, Serialize};

/// Abuse thresholds. The server writes its copy to `mail_settings`
/// (`ABUSE_POLICY_KEY`) at boot so pool-only paths (inbound feedback) read
/// the same numbers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AbusePolicy {
    /// New accounts start in the sandbox tier (team addresses only).
    pub sandbox_enabled: bool,
    /// Clean real sends needed (plus a verified domain) to leave the sandbox.
    pub sandbox_graduation_sends: i64,
    /// Daily caps for a domain's first days after verification; day N uses
    /// index N-1, afterwards the plan cap applies. Empty disables warm-up.
    pub warmup_daily_caps: Vec<i64>,
    /// Auto-pause when the rolling bounce rate exceeds this (0.04 = 4%).
    pub bounce_rate_max: f64,
    /// Auto-pause when the rolling complaint rate exceeds this (0.0008 = 0.08%).
    pub complaint_rate_max: f64,
    /// Sends in the window below which rates are not judged.
    pub min_volume: i64,
    pub window_hours: i64,
    /// Signups per client IP per hour.
    pub signup_per_ip_per_hour: i64,
    /// Signups per email domain per day (free-mail providers exempt).
    pub signup_per_domain_per_day: i64,
}

impl Default for AbusePolicy {
    fn default() -> Self {
        Self {
            sandbox_enabled: true,
            sandbox_graduation_sends: 10,
            warmup_daily_caps: vec![100, 200, 400, 800, 1600, 3200, 6400],
            bounce_rate_max: 0.04,
            complaint_rate_max: 0.0008,
            min_volume: 100,
            window_hours: 24,
            signup_per_ip_per_hour: 3,
            signup_per_domain_per_day: 10,
        }
    }
}

/// `mail_settings` key holding the JSON `AbusePolicy` in force.
pub const ABUSE_POLICY_KEY: &str = "abuse_policy";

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
    /// Fixed envelope sender (MAIL FROM) for real sends through a relay that
    /// only accepts approved addresses (OCI Email Delivery approves exact
    /// addresses, so a per-email VERP address would be rejected). `None` =
    /// VERP. Bounces then arrive as DSNs to this address / via the relay's
    /// suppression mirror instead of being matched by return path.
    pub fixed_return_path: Option<String>,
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
    /// Where a customer upgrades (named in quota errors).
    pub upgrade_url: String,
    /// Abuse thresholds (sandbox, warm-up, auto-pause, signup throttles).
    pub abuse: AbusePolicy,
    /// DBL zone for link hosts (`dbl.spamhaus.org`); `None` disables.
    pub url_blocklist_zone: Option<String>,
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
