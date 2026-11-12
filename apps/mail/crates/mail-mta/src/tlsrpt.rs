//! SMTP TLS Reporting (RFC 8460): aggregates our own TLS outcomes per
//! destination domain and prepares reports for the domain's `rua` targets.
//! Sending the prepared report is left to the caller (mail-core's queue).

use std::collections::HashMap;
use std::io::Write;
use std::net::IpAddr;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;

use crate::dns::MxResolver;

/// The policy that was in effect for a connection attempt.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Hash)]
pub struct PolicyInfo {
    /// `sts`, `tlsa` or `no-policy-found`.
    #[serde(rename = "policy-type")]
    pub policy_type: String,
    #[serde(rename = "policy-string")]
    pub policy_string: Vec<String>,
    #[serde(rename = "policy-domain")]
    pub policy_domain: String,
    #[serde(rename = "mx-host", skip_serializing_if = "Vec::is_empty")]
    pub mx_host: Vec<String>,
}

impl PolicyInfo {
    pub fn none(domain: &str) -> Self {
        PolicyInfo {
            policy_type: "no-policy-found".into(),
            policy_string: Vec::new(),
            policy_domain: domain.to_owned(),
            mx_host: Vec::new(),
        }
    }
}

/// One failed session class.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Hash)]
pub struct TlsFailure {
    #[serde(rename = "result-type")]
    pub result_type: String,
    #[serde(rename = "sending-mta-ip", skip_serializing_if = "Option::is_none")]
    pub sending_mta_ip: Option<IpAddr>,
    #[serde(rename = "receiving-mx-hostname", skip_serializing_if = "Option::is_none")]
    pub receiving_mx_hostname: Option<String>,
    #[serde(rename = "receiving-ip", skip_serializing_if = "Option::is_none")]
    pub receiving_ip: Option<IpAddr>,
    #[serde(rename = "failed-session-count")]
    pub failed_session_count: u64,
    #[serde(rename = "failure-reason-code", skip_serializing_if = "Option::is_none")]
    pub failure_reason_code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    #[serde(rename = "total-successful-session-count")]
    pub total_successful_session_count: u64,
    #[serde(rename = "total-failure-session-count")]
    pub total_failure_session_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PolicyReport {
    pub policy: PolicyInfo,
    pub summary: Summary,
    #[serde(rename = "failure-details", skip_serializing_if = "Vec::is_empty")]
    pub failure_details: Vec<TlsFailure>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DateRange {
    #[serde(rename = "start-datetime")]
    pub start_datetime: DateTime<Utc>,
    #[serde(rename = "end-datetime")]
    pub end_datetime: DateTime<Utc>,
}

/// A complete RFC 8460 §4 report document.
#[derive(Debug, Clone, Serialize)]
pub struct TlsReport {
    #[serde(rename = "organization-name")]
    pub organization_name: String,
    #[serde(rename = "date-range")]
    pub date_range: DateRange,
    #[serde(rename = "contact-info")]
    pub contact_info: String,
    #[serde(rename = "report-id")]
    pub report_id: String,
    pub policies: Vec<PolicyReport>,
}

/// A report ready to be mailed/posted to the domain's `rua` targets.
#[derive(Debug, Clone)]
pub struct OutgoingTlsReport {
    pub domain: String,
    pub rua: Vec<String>,
    pub report: TlsReport,
    pub json: String,
    pub gzip: Vec<u8>,
    pub filename: String,
}

#[derive(Default)]
struct DomainStats {
    policy: Option<PolicyInfo>,
    successes: u64,
    failures: HashMap<TlsFailure, u64>,
    window_start: Option<DateTime<Utc>>,
}

/// In-memory aggregation with optional Postgres persistence.
pub struct TlsReportCollector {
    domains: Mutex<HashMap<String, DomainStats>>,
    org: String,
    contact: String,
    sending_ip: Option<IpAddr>,
    db: Option<PgPool>,
}

impl TlsReportCollector {
    pub fn new(org: String, contact: String, sending_ip: Option<IpAddr>, db: Option<PgPool>) -> Self {
        TlsReportCollector {
            domains: Mutex::new(HashMap::new()),
            org,
            contact,
            sending_ip,
            db,
        }
    }

    fn with_domain<R>(&self, domain: &str, f: impl FnOnce(&mut DomainStats) -> R) -> R {
        let mut map = match self.domains.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        let stats = map.entry(domain.to_lowercase()).or_default();
        stats.window_start.get_or_insert_with(Utc::now);
        f(stats)
    }

    pub fn record_success(&self, domain: &str, policy: PolicyInfo) {
        self.with_domain(domain, |s| {
            s.policy = Some(policy);
            s.successes += 1;
        });
    }

    pub fn record_failure(&self, domain: &str, policy: PolicyInfo, mut failure: TlsFailure) {
        failure.sending_mta_ip = self.sending_ip;
        failure.failed_session_count = 0;
        tracing::warn!(domain, result_type = %failure.result_type, mx = ?failure.receiving_mx_hostname, "tls failure recorded for TLS-RPT");
        let db_row = (domain.to_lowercase(), policy.policy_type.clone(), failure.clone());
        self.with_domain(domain, |s| {
            s.policy = Some(policy);
            *s.failures.entry(failure).or_insert(0) += 1;
        });
        if let Some(pool) = self.db.clone() {
            tokio::spawn(async move {
                let (domain, policy_type, f) = db_row;
                let res = sqlx::query(
                    "INSERT INTO mta_tls_failures (domain, policy_type, result_type, mx_host, receiving_ip, reason) \
                     VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(domain)
                .bind(policy_type)
                .bind(&f.result_type)
                .bind(&f.receiving_mx_hostname)
                .bind(f.receiving_ip.map(|ip| ip.to_string()))
                .bind(&f.failure_reason_code)
                .execute(&pool)
                .await;
                if let Err(e) = res {
                    tracing::error!(error = %e, "could not persist tls failure");
                }
            });
        }
    }

    /// Domains with any activity in the current window.
    pub fn active_domains(&self) -> Vec<String> {
        match self.domains.lock() {
            Ok(m) => m.keys().cloned().collect(),
            Err(p) => p.into_inner().keys().cloned().collect(),
        }
    }

    /// Builds (and clears) the report for one domain.
    pub fn take_report(&self, domain: &str) -> Option<TlsReport> {
        let mut map = match self.domains.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        let stats = map.remove(&domain.to_lowercase())?;
        let total_failures: u64 = stats.failures.values().sum();
        if stats.successes == 0 && total_failures == 0 {
            return None;
        }
        let start = stats.window_start.unwrap_or_else(Utc::now);
        let end = Utc::now();
        let policy = stats.policy.unwrap_or_else(|| PolicyInfo::none(domain));
        let failure_details = stats
            .failures
            .into_iter()
            .map(|(mut f, n)| {
                f.failed_session_count = n;
                f
            })
            .collect();
        Some(TlsReport {
            organization_name: self.org.clone(),
            date_range: DateRange {
                start_datetime: start,
                end_datetime: end,
            },
            contact_info: self.contact.clone(),
            report_id: format!("{}@{}", end.format("%Y-%m-%dT%H%M%SZ"), domain),
            policies: vec![PolicyReport {
                policy,
                summary: Summary {
                    total_successful_session_count: stats.successes,
                    total_failure_session_count: total_failures,
                },
                failure_details,
            }],
        })
    }

    /// Parses `v=TLSRPTv1; rua=mailto:a@b,https://...` into report URIs.
    pub fn parse_rua(records: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for record in records {
            if !record.contains("v=TLSRPTv1") {
                continue;
            }
            for part in record.split(';') {
                if let Some(v) = part.trim().strip_prefix("rua=") {
                    out.extend(v.split(',').map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()));
                }
            }
        }
        out
    }

    /// Sender stub: for every active domain that publishes a TLSRPT record,
    /// build the report, gzip it, persist it as `prepared` and hand it back.
    pub async fn prepare_reports(&self, resolver: &MxResolver) -> Vec<OutgoingTlsReport> {
        let mut out = Vec::new();
        for domain in self.active_domains() {
            let rua = match resolver.txt(&format!("_smtp._tls.{domain}")).await {
                Ok(records) => Self::parse_rua(&records),
                Err(_) => Vec::new(),
            };
            if rua.is_empty() {
                continue;
            }
            let Some(report) = self.take_report(&domain) else {
                continue;
            };
            let json = match serde_json::to_string(&report) {
                Ok(j) => j,
                Err(e) => {
                    tracing::error!(domain, error = %e, "cannot serialise tls report");
                    continue;
                }
            };
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            let gzip = match enc.write_all(json.as_bytes()).and_then(|_| enc.finish()) {
                Ok(g) => g,
                Err(e) => {
                    tracing::error!(domain, error = %e, "cannot gzip tls report");
                    continue;
                }
            };
            let filename = format!(
                "{}!{}!{}!{}.json.gz",
                self.org.replace(' ', "-"),
                domain,
                report.date_range.start_datetime.timestamp(),
                report.date_range.end_datetime.timestamp()
            );
            if let Some(pool) = &self.db {
                let res = sqlx::query(
                    "INSERT INTO mta_tls_reports (domain, report_id, period_start, period_end, rua, report) \
                     VALUES ($1, $2, $3, $4, $5, $6::jsonb)",
                )
                .bind(&domain)
                .bind(&report.report_id)
                .bind(report.date_range.start_datetime)
                .bind(report.date_range.end_datetime)
                .bind(&rua)
                .bind(&json)
                .execute(pool)
                .await;
                if let Err(e) = res {
                    tracing::error!(domain, error = %e, "cannot persist tls report");
                }
            }
            out.push(OutgoingTlsReport {
                domain,
                rua,
                report,
                json,
                gzip,
                filename,
            });
        }
        out
    }
}
