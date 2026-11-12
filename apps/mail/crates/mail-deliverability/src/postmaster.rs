//! Google Postmaster Tools API v2 client: `domainStats:query` (spam rate,
//! auth success rate, delivery error rate, TLS rate; daily, last 7 days) and
//! `complianceStatus` (per-requirement SPF/DKIM/DMARC/spam-rate verdicts).
//!
//! Credentials are an owner-only step (Google Cloud project, Postmaster Tools
//! API enabled, the domain verified in Postmaster Tools and the service
//! account added as a user). Without them this job is a logged no-op.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::RsaPrivateKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use time::{Date, Duration, OffsetDateTime};
use uuid::Uuid;

use crate::config::{PostmasterConfig, PostmasterCreds};
use crate::error::{DlvError, Result};
use crate::state::AppState;

const API: &str = "https://gmailpostmastertools.googleapis.com/v2";
const SCOPE: &str = "https://www.googleapis.com/auth/postmaster.traffic.readonly";
const METRICS: [(&str, &str); 4] = [
    ("spam_rate", "SPAM_RATE"),
    ("auth_success_rate", "AUTH_SUCCESS_RATE"),
    ("delivery_error_rate", "DELIVERY_ERROR_RATE"),
    ("tls_encryption_rate", "TLS_ENCRYPTION_RATE"),
];

#[derive(Debug, Clone, Serialize)]
pub struct MetricPoint {
    pub metric: String,
    pub date: Option<String>,
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DomainResult {
    pub domain: String,
    pub points: Vec<MetricPoint>,
    pub compliance: Vec<(String, String)>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PostmasterSummary {
    pub enabled: bool,
    pub note: String,
    pub domains: Vec<DomainResult>,
}

#[derive(Deserialize)]
struct ServiceAccount {
    client_email: String,
    private_key: String,
    #[serde(default = "default_token_uri")]
    token_uri: String,
}

fn default_token_uri() -> String {
    "https://oauth2.googleapis.com/token".into()
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

fn service_account_assertion(sa: &ServiceAccount) -> Result<String> {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = json!({
        "iss": sa.client_email, "scope": SCOPE, "aud": sa.token_uri, "iat": now, "exp": now + 3600,
    });
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
    let signing_input = format!("{header}.{payload}");
    let key = RsaPrivateKey::from_pkcs8_pem(&sa.private_key)
        .map_err(|e| DlvError::Config(format!("service account private_key: {e}")))?;
    let signer = SigningKey::<Sha256>::new(key);
    let sig = signer.sign(signing_input.as_bytes()).to_bytes();
    Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

async fn access_token(http: &reqwest::Client, creds: &PostmasterCreds) -> Result<String> {
    let (url, form): (String, Vec<(&str, String)>) = match creds {
        PostmasterCreds::ServiceAccount { json } => {
            let sa: ServiceAccount = serde_json::from_str(json)
                .map_err(|e| DlvError::Config(format!("GOOGLE_POSTMASTER_SA_JSON: {e}")))?;
            let assertion = service_account_assertion(&sa)?;
            (
                sa.token_uri.clone(),
                vec![
                    ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer".into()),
                    ("assertion", assertion),
                ],
            )
        }
        PostmasterCreds::RefreshToken {
            client_id,
            client_secret,
            refresh_token,
        } => (
            default_token_uri(),
            vec![
                ("grant_type", "refresh_token".into()),
                ("client_id", client_id.clone()),
                ("client_secret", client_secret.clone()),
                ("refresh_token", refresh_token.clone()),
            ],
        ),
    };
    let resp = http.post(url).form(&form).send().await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(DlvError::other(format!("token endpoint HTTP {status}: {body}")));
    }
    Ok(resp.json::<TokenResponse>().await?.access_token)
}

fn date_json(d: Date) -> Value {
    json!({ "year": d.year(), "month": d.month() as u8, "day": d.day() })
}

fn point_value(v: &Value) -> Option<f64> {
    v.get("doubleValue")
        .or_else(|| v.get("floatValue"))
        .and_then(Value::as_f64)
        .or_else(|| v.get("intValue").and_then(|i| i.as_str()).and_then(|s| s.parse().ok()))
}

fn point_date(d: &Value) -> Option<String> {
    Some(format!(
        "{:04}-{:02}-{:02}",
        d.get("year")?.as_i64()?,
        d.get("month")?.as_i64()?,
        d.get("day")?.as_i64()?
    ))
}

async fn domain_stats(http: &reqwest::Client, token: &str, domain: &str) -> Result<Vec<MetricPoint>> {
    let today = OffsetDateTime::now_utc().date();
    let body = json!({
        "metricDefinitions": METRICS.iter().map(|(name, m)| json!({"name": name, "baseMetric": {"standardMetric": m}})).collect::<Vec<_>>(),
        "timeQuery": { "dateRanges": { "dateRanges": [ { "start": date_json(today - Duration::days(7)), "end": date_json(today - Duration::days(1)) } ] } },
        "aggregationGranularity": "DAILY",
        "pageSize": 200,
    });
    let resp = http
        .post(format!("{API}/domains/{domain}/domainStats:query"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(DlvError::other(format!("domainStats:query HTTP {status}: {text}")));
    }
    let v: Value = resp.json().await?;
    Ok(v
        .get("domainStats")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|s| MetricPoint {
                    metric: s.get("name").and_then(Value::as_str).unwrap_or("unknown").to_string(),
                    date: s.get("date").and_then(point_date),
                    value: s.get("value").and_then(point_value),
                })
                .collect()
        })
        .unwrap_or_default())
}

async fn compliance(http: &reqwest::Client, token: &str, domain: &str) -> Result<(Vec<(String, String)>, Value)> {
    let resp = http
        .get(format!("{API}/domains/{domain}/complianceStatus"))
        .bearer_auth(token)
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(DlvError::other(format!("complianceStatus HTTP {status}: {text}")));
    }
    let v: Value = resp.json().await?;
    let mut pairs = Vec::new();
    if let Some(data) = v.get("complianceData") {
        for (k, val) in data.as_object().into_iter().flatten() {
            if k.ends_with("Verdict") {
                pairs.push((k.clone(), val.as_str().unwrap_or("?").to_string()));
            }
        }
        for row in data.get("rowData").and_then(Value::as_array).into_iter().flatten() {
            let name = row
                .as_object()
                .and_then(|o| o.values().find_map(|x| x.as_str().filter(|s| s.chars().all(|c| c.is_ascii_uppercase() || c == '_'))))
                .unwrap_or("requirement");
            let verdict = row
                .as_object()
                .and_then(|o| o.iter().find(|(k, _)| k.to_lowercase().contains("verdict") || k.to_lowercase().contains("status")))
                .and_then(|(_, x)| x.as_str())
                .unwrap_or("?");
            pairs.push((name.to_string(), verdict.to_string()));
        }
    }
    Ok((pairs, v))
}

async fn store_points(state: &AppState, domain: &str, points: &[MetricPoint], compliance_raw: Option<&Value>) -> Result<()> {
    for p in points {
        let date = p.date.as_deref().and_then(|d| Date::parse(d, &time::macros::format_description!("[year]-[month]-[day]")).ok());
        sqlx::query(
            "INSERT INTO dlv_postmaster_results (id, domain, metric, stat_date, value, raw) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::new_v4())
        .bind(domain)
        .bind(&p.metric)
        .bind(date)
        .bind(p.value)
        .bind(json!({}))
        .execute(&state.pool)
        .await?;
    }
    if let Some(raw) = compliance_raw {
        sqlx::query(
            "INSERT INTO dlv_postmaster_results (id, domain, metric, stat_date, value, raw) VALUES ($1, $2, 'compliance', NULL, NULL, $3)",
        )
        .bind(Uuid::new_v4())
        .bind(domain)
        .bind(raw)
        .execute(&state.pool)
        .await?;
    }
    Ok(())
}

async fn run_enabled(state: &AppState, cfg: &PostmasterConfig) -> Result<PostmasterSummary> {
    let token = access_token(&state.http, &cfg.creds).await?;
    let mut domains = Vec::new();
    for domain in &cfg.domains {
        let mut result = DomainResult {
            domain: domain.clone(),
            points: Vec::new(),
            compliance: Vec::new(),
            error: None,
        };
        match domain_stats(&state.http, &token, domain).await {
            Ok(points) => result.points = points,
            Err(e) => result.error = Some(e.to_string()),
        }
        let raw = match compliance(&state.http, &token, domain).await {
            Ok((pairs, raw)) => {
                result.compliance = pairs;
                Some(raw)
            }
            Err(e) => {
                result.error = Some(format!("{}; {e}", result.error.unwrap_or_default()));
                None
            }
        };
        store_points(state, domain, &result.points, raw.as_ref()).await?;
        tracing::info!(domain = %domain, points = result.points.len(), compliance = result.compliance.len(), error = ?result.error, "postmaster");
        domains.push(result);
    }
    Ok(PostmasterSummary {
        enabled: true,
        note: format!("{} domain(s) queried", domains.len()),
        domains,
    })
}

pub async fn run(state: &AppState) -> Result<PostmasterSummary> {
    match &state.cfg.postmaster {
        None => {
            let note = "Google Postmaster Tools: no credentials configured (set GOOGLE_POSTMASTER_SA_JSON or GOOGLE_POSTMASTER_CLIENT_ID/CLIENT_SECRET/REFRESH_TOKEN); skipping";
            tracing::info!(note);
            Ok(PostmasterSummary {
                enabled: false,
                note: note.into(),
                domains: Vec::new(),
            })
        }
        Some(cfg) => run_enabled(state, cfg).await,
    }
}
