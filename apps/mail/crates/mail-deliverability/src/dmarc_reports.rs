//! DMARC aggregate results from mail-inbound's `inb_*` tables, when present:
//! pass rate per source IP over the last 30 days.
//!
//! mail-inbound's schema is still landing, so the table and column names are
//! discovered from `information_schema` and the query is only run when a
//! recognisable shape (source IP + count + DKIM/SPF or pass columns) exists.
//! Otherwise the job records "not available" with the reason.

use serde::Serialize;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::Result;
use crate::state::AppState;
use crate::store;

#[derive(Debug, Clone, Serialize)]
pub struct DmarcSource {
    pub source_ip: String,
    pub total: i64,
    pub passed: i64,
    pub pass_rate: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DmarcSummary {
    pub available: bool,
    pub table: Option<String>,
    pub reason: Option<String>,
    pub sources: Vec<DmarcSource>,
}

fn pick<'a>(cols: &'a [String], candidates: &[&str]) -> Option<&'a String> {
    candidates.iter().find_map(|c| cols.iter().find(|col| col.as_str() == *c))
}

fn quote(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

struct Shape {
    ip: String,
    count: Option<String>,
    pass_expr: String,
    time: Option<String>,
}

fn detect(cols: &[String]) -> Option<Shape> {
    let ip = pick(cols, &["source_ip", "ip", "source"])?;
    let count = pick(cols, &["count", "message_count", "messages", "cnt"]);
    let pass_expr = if let Some(p) = pick(cols, &["dmarc_pass", "passed", "pass", "aligned"]) {
        format!("({})::int", quote(p))
    } else {
        let dkim = pick(cols, &["dkim", "dkim_result", "dmarc_dkim", "dkim_aligned"])?;
        let spf = pick(cols, &["spf", "spf_result", "dmarc_spf", "spf_aligned"])?;
        format!(
            "(lower({}::text) = 'pass' OR lower({}::text) = 'pass')::int",
            quote(dkim),
            quote(spf)
        )
    };
    let time = pick(
        cols,
        &["received_at", "created_at", "begin_at", "period_start", "date_begin", "reported_at"],
    );
    Some(Shape {
        ip: quote(ip),
        count: count.map(|c| quote(c)),
        pass_expr,
        time: time.map(|t| quote(t)),
    })
}

async fn query(pool: &PgPool, table: &str, shape: &Shape) -> Result<Vec<DmarcSource>> {
    let count = shape.count.as_deref().unwrap_or("1");
    let time_filter = shape
        .time
        .as_ref()
        .map(|t| format!("WHERE {t} >= now() - interval '30 days'"))
        .unwrap_or_default();
    let sql = format!(
        "SELECT {ip}::text AS source_ip,
                sum({count})::bigint AS total,
                sum({count} * {pass})::bigint AS passed
         FROM {table} {time_filter}
         GROUP BY 1 ORDER BY 2 DESC LIMIT 200",
        ip = shape.ip,
        pass = shape.pass_expr,
        table = quote(table),
    );
    let rows = sqlx::query(&sql).fetch_all(pool).await?;
    rows.iter()
        .map(|r| {
            let total: i64 = r.try_get("total")?;
            let passed: i64 = r.try_get("passed")?;
            Ok(DmarcSource {
                source_ip: r.try_get("source_ip")?,
                total,
                passed,
                pass_rate: (total > 0).then(|| passed as f64 / total as f64),
            })
        })
        .collect()
}

async fn store_sources(pool: &PgPool, sources: &[DmarcSource]) -> Result<()> {
    for s in sources {
        sqlx::query(
            "INSERT INTO dlv_dmarc_sources (id, source_ip, total, passed, pass_rate) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::new_v4())
        .bind(&s.source_ip)
        .bind(s.total)
        .bind(s.passed)
        .bind(s.pass_rate)
        .execute(pool)
        .await?;
    }
    Ok(())
}

fn unavailable(reason: impl Into<String>) -> DmarcSummary {
    DmarcSummary {
        available: false,
        table: None,
        reason: Some(reason.into()),
        sources: Vec::new(),
    }
}

pub async fn run(state: &AppState) -> Result<DmarcSummary> {
    let pool = &state.pool;
    let candidates = store::tables_like(pool, "inb\\_%dmarc%").await?;
    if candidates.is_empty() {
        let note = "no inb_*dmarc* table yet (mail-inbound not migrated in this database)";
        tracing::info!(note, "dmarc aggregate: skipped");
        return Ok(unavailable(note));
    }
    for table in &candidates {
        let cols = store::columns(pool, table).await?;
        let Some(shape) = detect(&cols) else {
            continue;
        };
        let sources = query(pool, table, &shape).await?;
        store_sources(pool, &sources).await?;
        tracing::info!(table = %table, sources = sources.len(), "dmarc aggregate");
        return Ok(DmarcSummary {
            available: true,
            table: Some(table.clone()),
            reason: None,
            sources,
        });
    }
    Ok(unavailable(format!(
        "found {} but no recognisable source_ip/count/dkim+spf columns",
        candidates.join(", ")
    )))
}
