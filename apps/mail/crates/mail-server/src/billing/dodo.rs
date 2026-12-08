//! Minimal Dodo Payments REST client: checkout sessions, customer-portal
//! links and usage-event ingestion. Test mode by default; `DODO_API_BASE`
//! overrides the host (local mock in verification).

use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::env::{opt as env_opt, or as env_or};

#[derive(Debug, Clone)]
pub struct DodoConfig {
    pub api_key: String,
    pub base_url: String,
    pub environment: String,
    pub webhook_secret: Option<String>,
    pub return_url: String,
    /// Meter event name for overage emails.
    pub overage_event_name: String,
}

pub struct Dodo {
    pub cfg: DodoConfig,
    http: reqwest::Client,
}

#[derive(Debug, Deserialize)]
pub struct CheckoutSession {
    pub session_id: String,
    pub checkout_url: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum DodoError {
    #[error("Dodo request failed: {0}")]
    Http(String),
    #[error("Dodo answered HTTP {status}: {body}")]
    Status { status: u16, body: String },
}

impl Dodo {
    /// `None` when `DODO_API_KEY` is unset. Live mode needs an explicit
    /// `DODO_ENVIRONMENT=live_mode`; anything else is test mode.
    pub fn from_env(default_return_url: &str) -> anyhow::Result<Option<Self>> {
        let Some(api_key) = env_opt("DODO_API_KEY") else {
            return Ok(None);
        };
        let environment = if env_or("DODO_ENVIRONMENT", "test_mode") == "live_mode" {
            "live_mode"
        } else {
            "test_mode"
        };
        let default_base = if environment == "live_mode" {
            "https://live.dodopayments.com"
        } else {
            "https://test.dodopayments.com"
        };
        let cfg = DodoConfig {
            api_key,
            base_url: env_or("DODO_API_BASE", default_base)
                .trim_end_matches('/')
                .to_string(),
            environment: environment.to_string(),
            webhook_secret: env_opt("DODO_WEBHOOK_SECRET"),
            return_url: env_or("BILLING_RETURN_URL", default_return_url),
            overage_event_name: env_or("DODO_OVERAGE_EVENT_NAME", "scribase_mail.email.sent"),
        };
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Some(Self { cfg, http }))
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, DodoError> {
        let url = format!("{}{}", self.cfg.base_url, path);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.cfg.api_key)
            .json(body)
            .send()
            .await
            .map_err(|e| DodoError::Http(e.to_string()))?;
        Self::body(resp).await
    }

    async fn get(&self, path: &str) -> Result<Value, DodoError> {
        let url = format!("{}{}", self.cfg.base_url, path);
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&self.cfg.api_key)
            .send()
            .await
            .map_err(|e| DodoError::Http(e.to_string()))?;
        Self::body(resp).await
    }

    async fn body(resp: reqwest::Response) -> Result<Value, DodoError> {
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| DodoError::Http(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(DodoError::Status {
                status,
                body: text.chars().take(500).collect(),
            });
        }
        serde_json::from_str(&text).map_err(|e| DodoError::Http(format!("bad JSON: {e}")))
    }

    /// Hosted checkout for one product. `quantity` buys that many units (a
    /// pay-as-you-go credits pack is a $1 one-time product bought `amount /
    /// 100` times, the same pattern Scribase's own top-up flow uses).
    /// `return_url` overrides the configured one (the dashboard sends its
    /// own `success_url`).
    pub async fn create_checkout(
        &self,
        product_id: &str,
        quantity: i64,
        email: &str,
        name: &str,
        metadata: Value,
        return_url: Option<&str>,
    ) -> Result<CheckoutSession, DodoError> {
        let body = json!({
            "product_cart": [{ "product_id": product_id, "quantity": quantity.max(1) }],
            "customer": { "email": email, "name": name },
            "metadata": metadata,
            "return_url": return_url.unwrap_or(&self.cfg.return_url),
            "feature_flags": { "allow_discount_code": true, "allow_tax_id": true },
        });
        let v = self.post("/checkouts", &body).await?;
        serde_json::from_value(v).map_err(|e| DodoError::Http(format!("checkout shape: {e}")))
    }

    /// The live status of a checkout session (`payment_status`:
    /// `succeeded`, `processing`, `failed`, ...), for the return-URL confirm
    /// path. The browser redirect itself is never trusted; this asks Dodo.
    pub async fn retrieve_checkout(&self, session_id: &str) -> Result<Value, DodoError> {
        self.get(&format!("/checkouts/{session_id}")).await
    }

    /// Customer portal link (24 h).
    pub async fn portal_link(&self, customer_id: &str) -> Result<String, DodoError> {
        let path = format!(
            "/customers/{}/customer-portal/session?return_url={}",
            customer_id,
            urlencode(&self.cfg.return_url)
        );
        let v = self.post(&path, &json!({})).await?;
        v.get("link")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| DodoError::Http("portal response has no link".into()))
    }

    /// Ingest usage events (≤1000). Returns `ingested_count`.
    pub async fn ingest(&self, events: Vec<Value>) -> Result<u64, DodoError> {
        let v = self
            .post("/events/ingest", &json!({ "events": events }))
            .await?;
        Ok(v.get("ingested_count").and_then(Value::as_u64).unwrap_or(0))
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
