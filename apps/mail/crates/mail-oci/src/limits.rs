//! Tenancy service limits for `email-delivery` via the Limits API.
//!
//! Email Delivery itself exposes no "quota" endpoint; the numbers live in the
//! Limits service (`limits.<region>.oci.oraclecloud.com`, version
//! `20190729`). Limit names are reported verbatim so operators see exactly
//! what OCI calls them; the convenience fields are best-effort matches.

use crate::client::{with_query, OciClient};
use crate::error::OciError;
use crate::models::{LimitDefinition, LimitValue};

const BASE: &str = "/20190729";
const SERVICE: &str = "email-delivery";

#[derive(Debug, Clone, Default)]
pub struct SendingLimits {
    /// Raw `name → value` rows, one per scope/AD.
    pub values: Vec<LimitValue>,
    pub definitions: Vec<LimitDefinition>,
    /// Daily sending volume, if a limit name mentions "day".
    pub daily_messages: Option<i64>,
    /// Per-minute submission rate (`sendrate`).
    pub per_minute: Option<i64>,
    /// Largest accepted message in bytes (`max-message-size`).
    pub max_message_size: Option<i64>,
    pub approved_senders: Option<i64>,
    pub email_domains: Option<i64>,
    pub suppressions: Option<i64>,
}

/// First limit whose name contains any of `needles`, highest value wins.
fn pick(values: &[LimitValue], needles: &[&str]) -> Option<i64> {
    values
        .iter()
        .filter(|v| {
            let n = v.name.to_lowercase();
            needles.iter().any(|k| n.contains(k))
        })
        .filter_map(|v| v.value)
        .max()
}

impl OciClient {
    pub async fn list_limit_values(&self, service: &str) -> Result<Vec<LimitValue>, OciError> {
        let pq = with_query(
            &format!("{BASE}/limitValues"),
            &[
                ("compartmentId", Some(self.config().tenancy.as_str())),
                ("serviceName", Some(service)),
                ("limit", Some("500")),
            ],
        );
        self.get_all(&self.config().limits_host(), &pq).await
    }

    pub async fn list_limit_definitions(
        &self,
        service: &str,
    ) -> Result<Vec<LimitDefinition>, OciError> {
        let pq = with_query(
            &format!("{BASE}/limitDefinitions"),
            &[
                ("compartmentId", Some(self.config().tenancy.as_str())),
                ("serviceName", Some(service)),
                ("limit", Some("500")),
            ],
        );
        self.get_all(&self.config().limits_host(), &pq).await
    }

    /// Everything the Limits service knows about Email Delivery for this
    /// tenancy, plus best-effort picks of the numbers the relay pool needs.
    pub async fn get_sending_limits(&self) -> Result<SendingLimits, OciError> {
        let values = self.list_limit_values(SERVICE).await?;
        let definitions = match self.list_limit_definitions(SERVICE).await {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(error = %e, "limit definitions unavailable; continuing with values only");
                Vec::new()
            }
        };
        Ok(SendingLimits {
            daily_messages: pick(&values, &["emails-day", "per-day"]),
            per_minute: pick(&values, &["sendrate", "per-minute"]),
            max_message_size: pick(&values, &["message-size"]),
            approved_senders: pick(&values, &["approved-sender"]),
            email_domains: pick(&values, &["email-domain-count"]),
            suppressions: pick(&values, &["suppression"]),
            values,
            definitions,
        })
    }
}
