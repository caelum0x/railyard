//! Alert rules with thresholds, de-duplicated by rule key: a notification goes
//! out only when a rule flips inactive->active ("fired") or active->inactive
//! ("resolved"). Every transition is kept in `dlv_alert_history`.

pub mod notify;
pub mod rules;

use serde::Serialize;
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

use crate::error::Result;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Warn,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warn => "warn",
            Self::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub key: String,
    pub severity: Severity,
    pub message: String,
    pub details: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Transition {
    Fired,
    Resolved,
}

impl Transition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fired => "fired",
            Self::Resolved => "resolved",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Reconciled {
    pub fired: Vec<String>,
    pub resolved: Vec<String>,
    pub unchanged: usize,
}

struct Active {
    key: String,
    severity: String,
    message: String,
    /// False when every notification attempt so far failed: retry on the next run.
    notified: bool,
}

async fn active_keys(state: &AppState, prefix: &str) -> Result<Vec<Active>> {
    let rows = sqlx::query(
        "SELECT rule_key, severity, message, last_notified_at IS NOT NULL AS notified FROM dlv_alert_state
         WHERE active AND left(rule_key, length($1)) = $1",
    )
    .bind(prefix)
    .fetch_all(&state.pool)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(Active {
                key: r.try_get("rule_key")?,
                severity: r.try_get("severity")?,
                message: r.try_get("message")?,
                notified: r.try_get("notified")?,
            })
        })
        .collect()
}

async fn record(
    state: &AppState,
    transition: Transition,
    key: &str,
    severity: &str,
    message: &str,
    details: &Value,
) -> Result<()> {
    let (via, err) = notify::send(state, transition, key, severity, message, details).await;
    sqlx::query(
        "INSERT INTO dlv_alert_history (id, rule_key, transition, severity, message, details, notified_via, notify_error)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::new_v4())
    .bind(key)
    .bind(transition.as_str())
    .bind(severity)
    .bind(message)
    .bind(details)
    .bind(&via)
    .bind(&err)
    .execute(&state.pool)
    .await?;
    if !via.is_empty() {
        sqlx::query("UPDATE dlv_alert_state SET last_notified_at = now() WHERE rule_key = $1")
            .bind(key)
            .execute(&state.pool)
            .await?;
    }
    tracing::warn!(key, transition = transition.as_str(), severity, message, via = ?via, error = ?err, "alert");
    Ok(())
}

/// Compare `findings` (every rule currently violated under `prefix`) with the
/// stored state; fire new ones, resolve vanished ones, touch the rest. Keys in
/// `hold` had an indeterminate check this run (e.g. a refused DNSBL query) and
/// are neither fired nor resolved.
pub async fn reconcile(state: &AppState, prefix: &str, findings: &[Finding], hold: &[String]) -> Result<Reconciled> {
    let active = active_keys(state, prefix).await?;
    let mut out = Reconciled::default();

    for f in findings {
        if let Some(prev) = active.iter().find(|a| a.key == f.key) {
            sqlx::query(
                "UPDATE dlv_alert_state SET message = $2, severity = $3, last_evaluated = now() WHERE rule_key = $1",
            )
            .bind(&f.key)
            .bind(&f.message)
            .bind(f.severity.as_str())
            .execute(&state.pool)
            .await?;
            if prev.notified {
                out.unchanged += 1;
            } else {
                // Still active and nobody has heard about it yet: retry delivery.
                record(state, Transition::Fired, &f.key, f.severity.as_str(), &f.message, &f.details).await?;
                out.fired.push(f.key.clone());
            }
            continue;
        }
        sqlx::query(
            "INSERT INTO dlv_alert_state (rule_key, active, severity, message, since, last_evaluated)
             VALUES ($1, true, $2, $3, now(), now())
             ON CONFLICT (rule_key) DO UPDATE
               SET active = true, severity = EXCLUDED.severity, message = EXCLUDED.message,
                   since = now(), last_evaluated = now()",
        )
        .bind(&f.key)
        .bind(f.severity.as_str())
        .bind(&f.message)
        .execute(&state.pool)
        .await?;
        record(state, Transition::Fired, &f.key, f.severity.as_str(), &f.message, &f.details).await?;
        out.fired.push(f.key.clone());
    }

    for prev in active {
        if findings.iter().any(|f| f.key == prev.key) {
            continue;
        }
        if hold.contains(&prev.key) {
            tracing::info!(key = %prev.key, "alert held: check was indeterminate this run");
            out.unchanged += 1;
            continue;
        }
        sqlx::query(
            "UPDATE dlv_alert_state SET active = false, since = now(), last_evaluated = now(), last_notified_at = NULL WHERE rule_key = $1",
        )
        .bind(&prev.key)
        .execute(&state.pool)
        .await?;
        let msg = format!("resolved: {}", prev.message);
        record(state, Transition::Resolved, &prev.key, &prev.severity, &msg, &Value::Null).await?;
        out.resolved.push(prev.key);
    }
    Ok(out)
}
