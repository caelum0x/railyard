//! Automatic pause: after every bounce or complaint the account's rolling
//! bounce and complaint rates are compared with the policy; a breach pauses
//! the account, writes the audit log, fires an `account.paused` webhook and
//! leaves an operator alert for the alert worker.

use serde_json::json;
use uuid::Uuid;

use crate::account::{AccountStatus, Actor};
use crate::config::{AbusePolicy, ABUSE_POLICY_KEY};
use crate::error::Result;
use crate::store::{AuditRecord, PgStore, ReputationStats};
use crate::timefmt::rfc3339;

/// Why an account was paused automatically.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PauseDecision {
    pub account_id: Uuid,
    pub reason: String,
    pub stats: ReputationStats,
}

impl AbusePolicy {
    /// The policy in force: the server's copy from `mail_settings`, else defaults.
    pub async fn load(store: &PgStore) -> AbusePolicy {
        match store.setting(ABUSE_POLICY_KEY).await {
            Ok(Some(json)) => serde_json::from_str(&json).unwrap_or_default(),
            _ => AbusePolicy::default(),
        }
    }

    /// Persist this policy so pool-only paths read the same thresholds.
    pub async fn save(&self, store: &PgStore) -> Result<()> {
        let json = serde_json::to_string(self).unwrap_or_else(|_| "{}".into());
        store.set_setting(ABUSE_POLICY_KEY, &json).await
    }

    /// The breach, if any, described for humans.
    pub fn breach(&self, s: &ReputationStats) -> Option<String> {
        if s.total < self.min_volume {
            return None;
        }
        if s.bounce_rate() > self.bounce_rate_max {
            return Some(format!(
                "bounce rate {:.2}% over the last {}h ({} of {} sends) exceeds {:.2}%",
                s.bounce_rate() * 100.0,
                self.window_hours,
                s.bounced,
                s.total,
                self.bounce_rate_max * 100.0
            ));
        }
        if s.complaint_rate() > self.complaint_rate_max {
            return Some(format!(
                "complaint rate {:.3}% over the last {}h ({} of {} sends) exceeds {:.3}%",
                s.complaint_rate() * 100.0,
                self.window_hours,
                s.complained,
                s.total,
                self.complaint_rate_max * 100.0
            ));
        }
        None
    }
}

/// Fan an account-level event out to the account's subscribed webhooks.
pub async fn emit_account_event(
    store: &PgStore,
    account_id: Uuid,
    event_type: &str,
    data: serde_json::Value,
) -> Result<()> {
    let event = store
        .insert_account_event(account_id, event_type, &data)
        .await?;
    let payload = json!({
        "type": event_type,
        "created_at": rfc3339(event.created_at),
        "data": data,
    });
    for endpoint in store.webhooks_for_event(account_id, event_type).await? {
        store
            .enqueue_webhook_delivery(&endpoint, event.id, &payload)
            .await?;
    }
    Ok(())
}

/// Re-check one account after a bounce or complaint; pause it on a breach.
/// Returns the decision when a pause happened now.
pub async fn review_account(
    store: &PgStore,
    account_id: Uuid,
    trigger: &str,
) -> Result<Option<PauseDecision>> {
    let policy = AbusePolicy::load(store).await;
    let account = store.account_by_id(account_id).await?;
    if account.status() != AccountStatus::Active {
        return Ok(None);
    }
    let stats = store.reputation(account_id, policy.window_hours).await?;
    let Some(breach) = policy.breach(&stats) else {
        return Ok(None);
    };
    let reason = format!("auto-paused: {breach}");
    store
        .set_account_status_with_reason(account_id, "paused", Some(&reason))
        .await?;
    store
        .audit(AuditRecord {
            account_id,
            actor: &Actor::system(),
            action: "account.paused",
            target_type: "account",
            target_id: Some(account_id.to_string()),
            detail: json!({ "reason": reason, "trigger": trigger, "stats": stats }),
        })
        .await?;
    let data = json!({
        "account_id": account_id,
        "status": "paused",
        "reason": reason,
        "stats": stats,
        "review": "An operator reviews paused accounts; reply to the alert or contact support to resume.",
    });
    emit_account_event(store, account_id, "account.paused", data.clone()).await?;
    store
        .insert_alert(Some(account_id), "account.auto_paused", "critical", &data)
        .await?;
    tracing::warn!(account = %account_id, %reason, "account auto-paused");
    Ok(Some(PauseDecision {
        account_id,
        reason,
        stats,
    }))
}

/// Operator resume: clears the pause, audits it, notifies the account.
pub async fn resume_account(store: &PgStore, account_id: Uuid, actor: &Actor) -> Result<()> {
    store
        .set_account_status_with_reason(account_id, "active", None)
        .await?;
    store
        .audit(AuditRecord {
            account_id,
            actor,
            action: "account.resumed",
            target_type: "account",
            target_id: Some(account_id.to_string()),
            detail: json!({}),
        })
        .await?;
    emit_account_event(
        store,
        account_id,
        "account.resumed",
        json!({ "account_id": account_id, "status": "active" }),
    )
    .await
}
