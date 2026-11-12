//! Rule definitions: which check results become alert findings.

use serde_json::json;

use super::{Finding, Severity};
use crate::auth_health::{AuthResult, Status};
use crate::blocklist::{BlocklistResult, VerdictKind};
use crate::config::Thresholds;
use crate::stats::StatsSummary;

pub const PREFIX_BLOCKLIST: &str = "blocklist:";
pub const PREFIX_STATS: &str = "stats:";
pub const PREFIX_AUTH: &str = "auth:";

fn pct(rate: f64) -> String {
    format!("{:.2}%", rate * 100.0)
}

pub fn blocklist(results: &[BlocklistResult]) -> Vec<Finding> {
    results
        .iter()
        .filter(|r| r.verdict.kind == VerdictKind::Listed)
        .map(|r| Finding {
            key: format!("{PREFIX_BLOCKLIST}{}:{}", r.target, r.zone),
            severity: Severity::Critical,
            message: format!("{} is listed on {} ({})", r.target, r.list, r.verdict.detail),
            details: json!({ "target": r.target, "list": r.list, "zone": r.zone, "codes": r.verdict.codes }),
        })
        .collect()
}

/// Blocklist keys whose query was refused or failed: existing alerts stay as they are.
pub fn blocklist_hold(results: &[BlocklistResult]) -> Vec<String> {
    results
        .iter()
        .filter(|r| matches!(r.verdict.kind, VerdictKind::Refused | VerdictKind::Unknown))
        .map(|r| format!("{PREFIX_BLOCKLIST}{}:{}", r.target, r.zone))
        .collect()
}

pub fn stats(th: &Thresholds, s: &StatsSummary) -> Vec<Finding> {
    let mut out = Vec::new();
    if let Some(day) = s.windows.get("24h") {
        if day.total >= th.min_sample {
            if let Some(rate) = day.complaint_rate().filter(|r| *r > th.complaint_rate) {
                out.push(Finding {
                    key: format!("{PREFIX_STATS}complaint_rate_24h"),
                    severity: Severity::Critical,
                    message: format!(
                        "spam complaint rate {} over 24h ({} of {}) exceeds {}",
                        pct(rate),
                        day.complained,
                        day.total,
                        pct(th.complaint_rate)
                    ),
                    details: json!({ "rate": rate, "complained": day.complained, "total": day.total }),
                });
            }
            if let Some(rate) = day.bounce_rate().filter(|r| *r > th.bounce_rate) {
                out.push(Finding {
                    key: format!("{PREFIX_STATS}bounce_rate_24h"),
                    severity: Severity::Warn,
                    message: format!(
                        "bounce rate {} over 24h ({} of {}) exceeds {}",
                        pct(rate),
                        day.bounced,
                        day.total,
                        pct(th.bounce_rate)
                    ),
                    details: json!({ "rate": rate, "bounced": day.bounced, "total": day.total }),
                });
            }
        }
    }
    for p in &s.providers_24h {
        if p.counts.total >= th.min_sample {
            if let Some(rate) = p.counts.complaint_rate().filter(|r| *r > th.complaint_rate) {
                out.push(Finding {
                    key: format!("{PREFIX_STATS}complaint_rate_24h:{}", p.scope),
                    severity: Severity::Warn,
                    message: format!("complaint rate at {} is {} over 24h", p.scope, pct(rate)),
                    details: json!({ "provider": p.scope, "rate": rate }),
                });
            }
        }
    }
    if s.backlog_secs > th.backlog_secs {
        out.push(Finding {
            key: format!("{PREFIX_STATS}queue_backlog"),
            severity: Severity::Critical,
            message: format!(
                "queue backlog: oldest due message waiting {:.0} s (limit {:.0} s)",
                s.backlog_secs, th.backlog_secs
            ),
            details: json!({ "backlog_secs": s.backlog_secs }),
        });
    }
    out
}

pub fn auth(results: &[AuthResult]) -> Vec<Finding> {
    results
        .iter()
        .filter(|r| r.status == Status::Fail)
        .filter(|r| matches!(r.check, "dkim" | "spf" | "dmarc" | "ptr"))
        .map(|r| Finding {
            key: format!("{PREFIX_AUTH}{}:{}", r.subject, r.check),
            severity: if matches!(r.check, "dkim" | "spf") {
                Severity::Critical
            } else {
                Severity::Warn
            },
            message: format!("{} {} broken: {}", r.subject, r.check.to_uppercase(), r.detail),
            details: json!({ "subject": r.subject, "check": r.check, "detail": r.detail }),
        })
        .collect()
}
