//! Delivery statistics read from mail-core's tables (read-only): overall, per
//! recipient provider (by remote MX host or recipient domain), per sending
//! domain and per API key, over 1h / 24h / 7d. Snapshots go to
//! `dlv_stats_snapshots` so trends survive.

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::Result;
use crate::state::AppState;

pub const WINDOWS: [(&str, f64); 3] = [("1h", 3600.0), ("24h", 86_400.0), ("7d", 604_800.0)];

/// Google/Yahoo bulk-sender rule: complaints must stay under 0.3%.
pub const PROVIDER_HARD_LIMIT: f64 = 0.003;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub total: i64,
    pub delivered: i64,
    pub deferred: i64,
    pub bounced: i64,
    pub complained: i64,
    pub failed: i64,
}

impl Counts {
    fn rate(part: i64, total: i64) -> Option<f64> {
        (total > 0).then(|| part as f64 / total as f64)
    }
    pub fn delivery_rate(&self) -> Option<f64> {
        Self::rate(self.delivered, self.total)
    }
    pub fn bounce_rate(&self) -> Option<f64> {
        Self::rate(self.bounced, self.total)
    }
    pub fn complaint_rate(&self) -> Option<f64> {
        Self::rate(self.complained, self.total)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScopeCounts {
    pub scope: String,
    pub counts: Counts,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsSummary {
    pub windows: BTreeMap<String, Counts>,
    pub providers_24h: Vec<ScopeCounts>,
    pub accounts_24h: Vec<ScopeCounts>,
    pub domains_24h: Vec<ScopeCounts>,
    pub api_keys_24h: Vec<ScopeCounts>,
    /// How long the oldest due-but-unsent message has been waiting.
    pub backlog_secs: f64,
}

pub(crate) const EMAIL_COUNTS: &str = "
    count(*) FILTER (WHERE e.status NOT IN ('queued','scheduled','canceled'))               AS total,
    count(*) FILTER (WHERE e.status IN ('sent','delivered','opened','clicked','complained')) AS delivered,
    count(*) FILTER (WHERE e.status = 'delivery_delayed')                                   AS deferred,
    count(*) FILTER (WHERE e.status = 'bounced')                                            AS bounced,
    count(*) FILTER (WHERE e.status = 'complained')                                         AS complained,
    count(*) FILTER (WHERE e.status = 'failed')                                             AS failed";

/// Recipient provider from the answering MX host (`host`) or recipient domain (`dom`).
const PROVIDER_CASE: &str = "CASE
    WHEN host LIKE '%.google.com' OR dom IN ('gmail.com','googlemail.com') THEN 'gmail'
    WHEN host LIKE '%.outlook.com' OR dom IN ('outlook.com','hotmail.com','live.com','msn.com','hotmail.co.uk','outlook.de','hotmail.fr') THEN 'outlook'
    WHEN host LIKE '%.yahoodns.net' OR dom IN ('yahoo.com','ymail.com','aol.com','yahoo.co.uk','rocketmail.com','yahoo.fr','yahoo.de') THEN 'yahoo'
    ELSE 'other' END";

fn counts_from(row: &PgRow) -> Result<Counts> {
    Ok(Counts {
        total: row.try_get("total")?,
        delivered: row.try_get("delivered")?,
        deferred: row.try_get("deferred")?,
        bounced: row.try_get("bounced")?,
        complained: row.try_get("complained")?,
        failed: row.try_get("failed")?,
    })
}

pub async fn overall(pool: &PgPool, secs: f64) -> Result<Counts> {
    let sql = format!(
        "SELECT {EMAIL_COUNTS} FROM mail_emails e WHERE e.created_at >= now() - make_interval(secs => $1)"
    );
    let row = sqlx::query(&sql).bind(secs).fetch_one(pool).await?;
    counts_from(&row)
}

#[derive(Debug, Clone, Copy)]
pub enum Scope {
    Account,
    Domain,
    ApiKey,
}

pub async fn by_scope(pool: &PgPool, secs: f64, scope: Scope) -> Result<Vec<ScopeCounts>> {
    let (join, label) = match scope {
        Scope::Account => (
            "LEFT JOIN mail_accounts a ON a.id = e.account_id",
            "coalesce(a.name, e.account_id::text, 'unknown')",
        ),
        Scope::Domain => (
            "LEFT JOIN mail_domains d ON d.id = e.domain_id",
            "coalesce(d.name, e.domain_id::text, 'unknown')",
        ),
        Scope::ApiKey => (
            "LEFT JOIN mail_api_keys k ON k.id = e.api_key_id",
            "coalesce(k.name, e.api_key_id::text, 'unknown')",
        ),
    };
    let sql = format!(
        "SELECT {label} AS scope, {EMAIL_COUNTS} FROM mail_emails e {join}
         WHERE e.created_at >= now() - make_interval(secs => $1) GROUP BY 1 ORDER BY 1"
    );
    let rows = sqlx::query(&sql).bind(secs).fetch_all(pool).await?;
    rows.iter()
        .map(|r| {
            Ok(ScopeCounts {
                scope: r.try_get("scope")?,
                counts: counts_from(r)?,
            })
        })
        .collect()
}

/// Per recipient provider, from the per-recipient SMTP transcript plus
/// complaint events. `total` here counts delivery attempts.
pub async fn by_provider(pool: &PgPool, secs: f64) -> Result<Vec<ScopeCounts>> {
    let sql = format!(
        "WITH d AS (
            SELECT lower(split_part(rcpt, '@', 2)) AS dom, lower(coalesce(remote_host, '')) AS host, outcome
            FROM mail_deliveries WHERE created_at >= now() - make_interval(secs => $1)
        ), c AS (
            SELECT lower(split_part(m.to_addresses[1], '@', 2)) AS dom, '' AS host
            FROM mail_events ev JOIN mail_emails m ON m.id = ev.email_id
            WHERE ev.type = 'email.complained' AND ev.created_at >= now() - make_interval(secs => $1)
        ), u AS (
            SELECT {PROVIDER_CASE} AS provider,
                   (outcome = 'delivered')::int AS accepted, (outcome = 'deferred')::int AS deferred,
                   (outcome = 'bounced')::int AS bounced, 0 AS complained
            FROM d
            UNION ALL
            SELECT {PROVIDER_CASE} AS provider, 0, 0, 0, 1 FROM c
        )
        SELECT provider,
               sum(accepted + deferred + bounced)::bigint AS total,
               sum(accepted)::bigint AS delivered, sum(deferred)::bigint AS deferred,
               sum(bounced)::bigint AS bounced, sum(complained)::bigint AS complained, 0::bigint AS failed
        FROM u GROUP BY provider ORDER BY provider"
    );
    let rows = sqlx::query(&sql).bind(secs).fetch_all(pool).await?;
    rows.iter()
        .map(|r| {
            Ok(ScopeCounts {
                scope: r.try_get("provider")?,
                counts: counts_from(r)?,
            })
        })
        .collect()
}

/// Age in seconds of the most overdue due-and-unsent message (0 when none).
pub async fn backlog_secs(pool: &PgPool) -> Result<f64> {
    let row = sqlx::query(
        "SELECT coalesce(max(extract(epoch FROM now() - next_attempt_at)), 0)::float8 AS secs
         FROM mail_emails
         WHERE status IN ('queued', 'delivery_delayed')
           AND (scheduled_at IS NULL OR scheduled_at <= now())
           AND next_attempt_at <= now()",
    )
    .fetch_one(pool)
    .await?;
    Ok(row.try_get::<f64, _>("secs")?)
}

async fn snapshot(pool: &PgPool, window: &str, kind: &str, scope: &str, c: &Counts) -> Result<()> {
    sqlx::query(
        "INSERT INTO dlv_stats_snapshots (id, window_name, scope_kind, scope, total, delivered, deferred, bounced, complained, failed)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(Uuid::new_v4())
    .bind(window)
    .bind(kind)
    .bind(scope)
    .bind(c.total)
    .bind(c.delivered)
    .bind(c.deferred)
    .bind(c.bounced)
    .bind(c.complained)
    .bind(c.failed)
    .execute(pool)
    .await?;
    Ok(())
}

/// Compute every window and scope, snapshot them, return the summary.
pub async fn run(state: &AppState) -> Result<StatsSummary> {
    let pool = &state.pool;
    let mut windows = BTreeMap::new();
    for (name, secs) in WINDOWS {
        let c = overall(pool, secs).await?;
        snapshot(pool, name, "all", "all", &c).await?;
        windows.insert(name.to_string(), c);
    }
    let day = 86_400.0;
    let providers_24h = by_provider(pool, day).await?;
    let accounts_24h = by_scope(pool, day, Scope::Account).await?;
    let domains_24h = by_scope(pool, day, Scope::Domain).await?;
    let api_keys_24h = by_scope(pool, day, Scope::ApiKey).await?;
    for (kind, list) in [
        ("provider", &providers_24h),
        ("account", &accounts_24h),
        ("domain", &domains_24h),
        ("api_key", &api_keys_24h),
    ] {
        for sc in list {
            snapshot(pool, "24h", kind, &sc.scope, &sc.counts).await?;
        }
    }
    let backlog = backlog_secs(pool).await?;
    for (name, c) in &windows {
        tracing::info!(window = %name, total = c.total, delivered = c.delivered, bounced = c.bounced, complained = c.complained, "stats");
    }
    Ok(StatsSummary {
        windows,
        providers_24h,
        accounts_24h,
        domains_24h,
        api_keys_24h,
        backlog_secs: backlog,
    })
}
