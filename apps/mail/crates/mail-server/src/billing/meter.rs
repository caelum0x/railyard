//! Scheduled billing flush: apply due downgrades, turn month-to-date overage
//! into outbox rows (one increment per flush, stable event ids) and ingest
//! pending rows into the Dodo usage meter.

use std::sync::Arc;
use std::time::Duration;

use mail_core::account::Actor;
use mail_core::plan::period_key;
use mail_core::store::{AuditRecord, BillingUpdate};
use mail_core::PgStore;
use serde_json::json;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use super::dodo::Dodo;

/// Outcome of one flush, for logs and the admin endpoint.
#[derive(Debug, Default, serde::Serialize)]
pub struct FlushReport {
    pub downgraded: usize,
    pub increments_queued: usize,
    pub events_sent: usize,
    pub ingested_count: u64,
    pub error: Option<String>,
}

async fn apply_downgrades(store: &PgStore, report: &mut FlushReport) -> mail_core::Result<()> {
    for account_id in store.due_downgrades().await? {
        store.set_account_plan(account_id, "free").await?;
        store
            .upsert_billing_customer(
                account_id,
                BillingUpdate {
                    status: Some("cancelled"),
                    plan: Some("free"),
                    clear_downgrade: true,
                    event_type: Some("scheduled_downgrade"),
                    ..Default::default()
                },
            )
            .await?;
        store
            .audit(AuditRecord {
                account_id,
                actor: &Actor::system(),
                action: "account.plan_changed",
                target_type: "account",
                target_id: Some(account_id.to_string()),
                detail: json!({ "to": "free", "event": "scheduled_downgrade" }),
            })
            .await?;
        report.downgraded += 1;
    }
    Ok(())
}

/// Queue the overage not yet reported for every metered account.
async fn queue_increments(store: &PgStore, report: &mut FlushReport) -> mail_core::Result<()> {
    let period = period_key(OffsetDateTime::now_utc());
    for (account_id, _customer, included) in store.metered_accounts().await? {
        let (_, month) = store.usage_today_and_month(account_id).await?;
        let overage = (month - included).max(0);
        let (reported, seq) = store.overage_reported(account_id, &period).await?;
        let delta = overage - reported;
        if delta > 0 {
            store
                .insert_usage_report(account_id, &period, seq, delta)
                .await?;
            report.increments_queued += 1;
        }
    }
    Ok(())
}

/// Send pending outbox rows (≤1000) to the meter.
async fn ingest_pending(
    store: &PgStore,
    dodo: &Dodo,
    report: &mut FlushReport,
) -> mail_core::Result<()> {
    let pending = store.pending_usage_reports(1000).await?;
    if pending.is_empty() {
        return Ok(());
    }
    let customers: std::collections::HashMap<_, _> = store
        .metered_accounts()
        .await?
        .into_iter()
        .map(|(id, cust, _)| (id, cust))
        .collect();
    let now = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default();
    let mut ids = Vec::new();
    let mut events = Vec::new();
    for r in &pending {
        let Some(customer) = customers.get(&r.account_id) else {
            continue;
        };
        ids.push(r.event_id.clone());
        events.push(json!({
            "event_id": r.event_id,
            "customer_id": customer,
            "event_name": dodo.cfg.overage_event_name,
            "timestamp": now,
            "metadata": { "emails": r.quantity, "account_id": r.account_id, "period": r.period, "seq": r.seq },
        }));
    }
    if events.is_empty() {
        return Ok(());
    }
    match dodo.ingest(events).await {
        Ok(n) => {
            store.mark_usage_reports(&ids, None).await?;
            report.events_sent = ids.len();
            report.ingested_count = n;
        }
        Err(e) => {
            let msg = e.to_string();
            store.mark_usage_reports(&ids, Some(&msg)).await?;
            report.error = Some(msg);
        }
    }
    Ok(())
}

/// One flush pass.
pub async fn flush(store: &PgStore, dodo: Option<&Dodo>) -> FlushReport {
    let mut report = FlushReport::default();
    if let Err(e) = apply_downgrades(store, &mut report).await {
        report.error = Some(format!("downgrades: {e}"));
    }
    if let Err(e) = queue_increments(store, &mut report).await {
        report.error = Some(format!("increments: {e}"));
    }
    if let Some(dodo) = dodo {
        if let Err(e) = ingest_pending(store, dodo, &mut report).await {
            report.error = Some(format!("ingest: {e}"));
        }
    }
    report
}

/// Run `flush` forever every `every`.
pub async fn run(store: PgStore, dodo: Option<Arc<Dodo>>, every: Duration) {
    loop {
        tokio::time::sleep(every).await;
        let report = flush(&store, dodo.as_deref()).await;
        if report.downgraded + report.increments_queued + report.events_sent > 0
            || report.error.is_some()
        {
            tracing::info!(?report, "billing flush");
        }
    }
}
