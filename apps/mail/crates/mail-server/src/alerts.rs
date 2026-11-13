//! Operator alert delivery: rows in `mail_abuse_alerts` are POSTed to
//! `ALERT_WEBHOOK_URL` and/or emailed to `ALERT_EMAIL_TO` through the system
//! sender (same shape as mail-deliverability's `DLV_ALERT_*`).

use std::sync::Arc;
use std::time::Duration;

use mail_core::store::AbuseAlert;
use mail_core::{CoreConfig, CoreSender, PgStore};
use mail_types::{EmailSender, OutgoingEmail};
use serde_json::json;

use crate::env::opt as env_opt;

#[derive(Clone, Debug)]
pub struct AlertConfig {
    pub webhook_url: Option<String>,
    pub email_to: Option<String>,
    pub email_from: Option<String>,
}

impl AlertConfig {
    pub fn from_env(system_from: Option<&str>) -> Self {
        Self {
            webhook_url: env_opt("ALERT_WEBHOOK_URL"),
            email_to: env_opt("ALERT_EMAIL_TO"),
            email_from: env_opt("ALERT_EMAIL_FROM").or_else(|| system_from.map(str::to_string)),
        }
    }

    pub fn is_configured(&self) -> bool {
        self.webhook_url.is_some() || (self.email_to.is_some() && self.email_from.is_some())
    }
}

fn subject(alert: &AbuseAlert) -> String {
    format!(
        "[scribase-mail] {} {}{}",
        alert.severity,
        alert.kind,
        alert
            .account_id
            .map(|a| format!(" account {a}"))
            .unwrap_or_default()
    )
}

async fn deliver(
    cfg: &AlertConfig,
    http: &reqwest::Client,
    sender: &CoreSender,
    alert: &AbuseAlert,
) -> Result<(), String> {
    let payload = json!({
        "type": "alert",
        "id": alert.id,
        "kind": alert.kind,
        "severity": alert.severity,
        "account_id": alert.account_id,
        "detail": alert.detail.0,
        "created_at": mail_core::timefmt::rfc3339(alert.created_at),
    });
    if let Some(url) = &cfg.webhook_url {
        let resp = http
            .post(url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("webhook {url}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("webhook {url}: HTTP {}", resp.status()));
        }
    }
    if let (Some(to), Some(from)) = (&cfg.email_to, &cfg.email_from) {
        let body = serde_json::to_string_pretty(&payload).unwrap_or_default();
        sender
            .send(OutgoingEmail {
                from: from.clone(),
                to: vec![to.clone()],
                subject: subject(alert),
                html: None,
                text: Some(format!("Scribase Mail operator alert\n\n{body}\n")),
                reply_to: None,
                tags: vec![("source".into(), "alert".into())],
            })
            .await
            .map_err(|e| format!("alert email: {e}"))?;
    }
    Ok(())
}

/// Poll undelivered alerts and deliver them. Without any sink configured the
/// rows stay (visible in `GET /admin/alerts`).
pub async fn run(store: PgStore, core_cfg: Arc<CoreConfig>, cfg: AlertConfig) {
    let http = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "alert worker: cannot build HTTP client");
            return;
        }
    };
    let sender = CoreSender::new(store.clone(), core_cfg);
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let alerts = match store.undelivered_alerts(20).await {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!(error = %e, "alert worker: query failed");
                continue;
            }
        };
        for alert in alerts {
            match deliver(&cfg, &http, &sender, &alert).await {
                Ok(()) => {
                    tracing::warn!(alert = %alert.id, kind = %alert.kind, account = ?alert.account_id, "operator alert delivered");
                    let _ = store.mark_alert_delivered(alert.id).await;
                }
                Err(e) => {
                    tracing::warn!(alert = %alert.id, error = %e, "operator alert delivery failed")
                }
            }
        }
    }
}
