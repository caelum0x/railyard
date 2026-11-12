//! `mail-deliverability` binary.
//!
//! ```text
//! mail-deliverability                 # serve /status + run every job on its interval
//! mail-deliverability run all         # run every job once, print JSON summaries
//! mail-deliverability run blocklist   # one job: blocklist | auth_health | stats | dmarc_reports | postmaster
//! mail-deliverability status          # print the /status.json report
//! ```
//! Environment is documented in `src/config.rs`.

use anyhow::{bail, Context};
use mail_deliverability::jobs::{self, Job};
use mail_deliverability::{router, status, store, AppState, Config};

async fn bootstrap() -> anyhow::Result<AppState> {
    let cfg = Config::from_env().context("configuration")?;
    let pool = store::connect(&cfg.database_url).await.context("connect to Postgres")?;
    store::migrate(&pool).await.context("run dlv_ migrations")?;
    AppState::new(pool, cfg).context("build state")
}

async fn serve(state: AppState) -> anyhow::Result<()> {
    let handles = jobs::spawn_scheduler(state.clone());
    let addr = state.cfg.bind_addr.clone();
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    tracing::info!(%addr, resolver = %state.dns.description, "mail-deliverability listening");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutting down");
        })
        .await
        .context("http server")?;
    for h in handles {
        h.abort();
    }
    Ok(())
}

async fn run_once(state: &AppState, which: &str) -> anyhow::Result<()> {
    let results = if which == "all" {
        jobs::run_all(state).await
    } else {
        let job = Job::parse(which).with_context(|| format!("unknown job `{which}`"))?;
        vec![(job, jobs::run_job(state, job).await)]
    };
    let mut failed = false;
    for (job, r) in results {
        match r {
            Ok(v) => println!("{}", serde_json::json!({ "job": job.name(), "ok": true, "summary": v })),
            Err(e) => {
                failed = true;
                println!("{}", serde_json::json!({ "job": job.name(), "ok": false, "error": e.to_string() }));
            }
        }
    }
    if failed {
        bail!("one or more jobs failed");
    }
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,hickory_resolver=warn,hickory_proto=warn,hickory_net=warn")),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let state = bootstrap().await?;
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] | ["serve"] => serve(state).await,
        ["run", which] => run_once(&state, which).await,
        ["run"] => run_once(&state, "all").await,
        ["status"] => {
            let report = status::build(&state).await.context("build report")?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        other => bail!("usage: mail-deliverability [serve | run <job|all> | status]; got {other:?}"),
    }
}
