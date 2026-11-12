//! Scheduled jobs. Each run is recorded in `dlv_check_runs`; failures are
//! values, never panics, so one bad lookup cannot take the monitor down.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::task::JoinHandle;

use crate::alerts::{self, rules};
use crate::config::Intervals;
use crate::error::Result;
use crate::state::AppState;
use crate::{auth_health, blocklist, dmarc_reports, postmaster, stats, store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Blocklist,
    AuthHealth,
    Stats,
    DmarcReports,
    Postmaster,
}

impl Job {
    pub const ALL: [Job; 5] = [
        Job::Blocklist,
        Job::AuthHealth,
        Job::Stats,
        Job::DmarcReports,
        Job::Postmaster,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Blocklist => "blocklist",
            Self::AuthHealth => "auth_health",
            Self::Stats => "stats",
            Self::DmarcReports => "dmarc_reports",
            Self::Postmaster => "postmaster",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|j| j.name() == s.trim().to_ascii_lowercase().replace('-', "_"))
    }

    fn interval(self, i: &Intervals) -> Duration {
        Duration::from_secs(match self {
            Self::Blocklist => i.blocklist_secs,
            Self::AuthHealth => i.auth_secs,
            Self::Stats => i.stats_secs,
            Self::DmarcReports => i.dmarc_secs,
            Self::Postmaster => i.postmaster_secs,
        })
    }
}

async fn run_blocklist(state: &AppState) -> Result<Value> {
    let domains = store::known_domains(&state.pool, &state.cfg.domains).await?;
    let results = blocklist::run(state, &state.cfg.sending_ips, &domains).await?;
    let count = |k| results.iter().filter(|r| r.verdict.kind == k).count();
    let alerts = alerts::reconcile(
        state,
        rules::PREFIX_BLOCKLIST,
        &rules::blocklist(&results),
        &rules::blocklist_hold(&results),
    )
    .await?;
    Ok(json!({
        "targets": { "ips": state.cfg.sending_ips.len(), "domains": domains.len() },
        "listed": count(blocklist::VerdictKind::Listed),
        "clean": count(blocklist::VerdictKind::Clean),
        "refused": count(blocklist::VerdictKind::Refused),
        "unknown": count(blocklist::VerdictKind::Unknown),
        "results": results,
        "alerts": alerts,
    }))
}

async fn run_auth(state: &AppState) -> Result<Value> {
    let domains = store::known_domains(&state.pool, &state.cfg.domains).await?;
    let results = auth_health::run(state, &domains, &state.cfg.sending_ips).await?;
    let count = |s| results.iter().filter(|r| r.status == s).count();
    let alerts = alerts::reconcile(state, rules::PREFIX_AUTH, &rules::auth(&results), &[]).await?;
    Ok(json!({
        "domains": domains,
        "ok": count(auth_health::Status::Ok),
        "warn": count(auth_health::Status::Warn),
        "fail": count(auth_health::Status::Fail),
        "skip": count(auth_health::Status::Skip),
        "results": results,
        "alerts": alerts,
    }))
}

async fn run_stats(state: &AppState) -> Result<Value> {
    let summary = stats::run(state).await?;
    let alerts = alerts::reconcile(state, rules::PREFIX_STATS, &rules::stats(&state.cfg.thresholds, &summary), &[]).await?;
    Ok(json!({ "summary": summary, "alerts": alerts }))
}

async fn execute(state: &AppState, job: Job) -> Result<Value> {
    match job {
        Job::Blocklist => run_blocklist(state).await,
        Job::AuthHealth => run_auth(state).await,
        Job::Stats => run_stats(state).await,
        Job::DmarcReports => Ok(serde_json::to_value(dmarc_reports::run(state).await?)?),
        Job::Postmaster => Ok(serde_json::to_value(postmaster::run(state).await?)?),
    }
}

/// Run one job once, recording start/finish in `dlv_check_runs`.
pub async fn run_job(state: &AppState, job: Job) -> Result<Value> {
    let run_id = store::start_run(&state.pool, job.name()).await?;
    tracing::info!(job = job.name(), run = %run_id, "job start");
    let outcome = execute(state, job).await.map_err(|e| e.to_string());
    store::finish_run(&state.pool, run_id, &outcome).await?;
    match outcome {
        Ok(v) => {
            tracing::info!(job = job.name(), "job done");
            Ok(v)
        }
        Err(e) => {
            tracing::error!(job = job.name(), error = %e, "job failed");
            Err(crate::error::DlvError::Other(e))
        }
    }
}

/// Run every job once, in order.
pub async fn run_all(state: &AppState) -> Vec<(Job, Result<Value>)> {
    let mut out = Vec::new();
    for job in Job::ALL {
        let r = run_job(state, job).await;
        out.push((job, r));
    }
    out
}

/// One tokio task per job: run, sleep its interval, repeat.
pub fn spawn_scheduler(state: AppState) -> Vec<JoinHandle<()>> {
    Job::ALL
        .into_iter()
        .map(|job| {
            let state = state.clone();
            tokio::spawn(async move {
                loop {
                    if let Err(e) = run_job(&state, job).await {
                        tracing::error!(job = job.name(), error = %e, "scheduled run failed");
                    }
                    tokio::time::sleep(job.interval(&state.cfg.intervals)).await;
                }
            })
        })
        .collect()
}
