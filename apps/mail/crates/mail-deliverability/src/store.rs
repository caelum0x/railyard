//! Pool, migrations and the small shared SQL helpers (`dlv_check_runs`).

use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::Result;

pub async fn connect(url: &str) -> Result<PgPool> {
    Ok(PgPoolOptions::new().max_connections(8).connect(url).await?)
}

/// Apply the `dlv_` schema. Every statement is `IF NOT EXISTS`, and it is run
/// directly rather than through sqlx's migrator because that shares one
/// `_sqlx_migrations` table with mail-core's numbered migrations.
pub async fn migrate(pool: &PgPool) -> Result<()> {
    sqlx::raw_sql(include_str!("../migrations/0001_dlv.sql"))
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn start_run(pool: &PgPool, job: &str) -> Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO dlv_check_runs (id, job) VALUES ($1, $2)")
        .bind(id)
        .bind(job)
        .execute(pool)
        .await?;
    Ok(id)
}

pub async fn finish_run(
    pool: &PgPool,
    id: Uuid,
    outcome: &std::result::Result<Value, String>,
) -> Result<()> {
    let (ok, error, summary) = match outcome {
        Ok(summary) => (true, None, summary.clone()),
        Err(e) => (false, Some(e.as_str()), Value::Object(Default::default())),
    };
    sqlx::query(
        "UPDATE dlv_check_runs SET finished_at = now(), ok = $2, error = $3, summary = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(ok)
    .bind(error)
    .bind(summary)
    .execute(pool)
    .await?;
    Ok(())
}

/// Does a table exist in the public schema? Used to read other crates' tables
/// only when they are present (mail-inbound may not be migrated yet).
pub async fn table_exists(pool: &PgPool, table: &str) -> Result<bool> {
    let row = sqlx::query(
        "SELECT EXISTS (SELECT 1 FROM information_schema.tables WHERE table_schema = 'public' AND table_name = $1) AS present",
    )
    .bind(table)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get::<bool, _>("present")?)
}

/// Column names of a public table.
pub async fn columns(pool: &PgPool, table: &str) -> Result<Vec<String>> {
    let rows = sqlx::query(
        "SELECT column_name FROM information_schema.columns WHERE table_schema = 'public' AND table_name = $1",
    )
    .bind(table)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| Ok(r.try_get::<String, _>("column_name")?))
        .collect()
}

/// Public tables whose name matches a LIKE pattern.
pub async fn tables_like(pool: &PgPool, pattern: &str) -> Result<Vec<String>> {
    let rows = sqlx::query(
        "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public' AND table_name LIKE $1 ORDER BY table_name",
    )
    .bind(pattern)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|r| Ok(r.try_get::<String, _>("table_name")?))
        .collect()
}

/// Our sending domains: configured ones plus every row in `mail_domains`.
pub async fn known_domains(pool: &PgPool, configured: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = configured.to_vec();
    if table_exists(pool, "mail_domains").await? {
        let rows = sqlx::query("SELECT lower(name) AS name FROM mail_domains ORDER BY name")
            .fetch_all(pool)
            .await?;
        for r in rows {
            out.push(r.try_get::<String, _>("name")?);
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}
