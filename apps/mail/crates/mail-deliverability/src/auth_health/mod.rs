//! Auth health of our sending domains and IPs: SPF (lookup count <= 10),
//! DKIM selector present and equal to the key we sign with, DMARC policy,
//! MTA-STS policy, TLS-RPT, BIMI (optional) and PTR/FCrDNS.

mod ptr;
mod records;
mod spf;

use std::net::IpAddr;

use serde::Serialize;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::Result;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Skip,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthResult {
    /// Domain, or the sending IP for `ptr`.
    pub subject: String,
    pub check: &'static str,
    pub status: Status,
    pub detail: String,
}

impl AuthResult {
    pub fn new(subject: &str, check: &'static str, status: Status, detail: impl Into<String>) -> Self {
        Self {
            subject: subject.to_string(),
            check,
            status,
            detail: detail.into(),
        }
    }
}

/// The DKIM key mail-core signs with, per domain (read-only from `mail_domains`).
#[derive(Debug, Clone)]
pub struct SigningKey {
    pub selector: String,
    pub public_key_b64: String,
}

async fn signing_keys(pool: &PgPool) -> Result<Vec<(String, SigningKey)>> {
    if !crate::store::table_exists(pool, "mail_domains").await? {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT lower(name) AS name, dkim_selector, dkim_public_key_b64 FROM mail_domains",
    )
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| {
            Ok((
                r.try_get::<String, _>("name")?,
                SigningKey {
                    selector: r.try_get("dkim_selector")?,
                    public_key_b64: r.try_get("dkim_public_key_b64")?,
                },
            ))
        })
        .collect()
}

async fn store(pool: &PgPool, r: &AuthResult) -> Result<()> {
    sqlx::query(
        "INSERT INTO dlv_auth_results (id, subject, check_name, status, detail) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(&r.subject)
    .bind(r.check)
    .bind(r.status.as_str())
    .bind(&r.detail)
    .execute(pool)
    .await?;
    Ok(())
}

/// Run every check for every domain and sending IP; store and return results.
pub async fn run(state: &AppState, domains: &[String], ips: &[IpAddr]) -> Result<Vec<AuthResult>> {
    let keys = signing_keys(&state.pool).await?;
    let mut out = Vec::new();
    for domain in domains {
        let key = keys
            .iter()
            .find(|(d, _)| d == domain)
            .map(|(_, k)| k.clone())
            .unwrap_or_else(|| SigningKey {
                selector: state.cfg.dkim_selector.clone(),
                public_key_b64: String::new(),
            });
        out.push(spf::check(&state.dns, domain).await);
        out.push(records::dkim(&state.dns, domain, &key).await);
        out.push(records::dmarc(&state.dns, domain).await);
        out.push(records::mta_sts(&state.dns, &state.http, domain).await);
        out.push(records::tls_rpt(&state.dns, domain).await);
        out.push(records::bimi(&state.dns, domain).await);
    }
    for ip in ips {
        out.push(ptr::check(&state.dns, *ip).await);
    }
    for r in &out {
        store(&state.pool, r).await?;
        tracing::info!(subject = %r.subject, check = r.check, status = r.status.as_str(), detail = %r.detail, "auth health");
    }
    Ok(out)
}
