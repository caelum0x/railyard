//! IP warm-up: a per-sending-IP daily volume ramp with state in Postgres
//! (`mta_warmup_*` tables).

use chrono::{NaiveDate, Utc};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};

use crate::error::MtaError;

/// Outcome of asking for `n` sends today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarmupDecision {
    /// Quota reserved; `remaining` is what is left today after this reservation.
    Allowed { day_index: i64, cap: i64, remaining: i64 },
    /// Today's cap would be exceeded.
    Denied { day_index: i64, cap: i64, sent: i64 },
}

/// Current warm-up state for the IP.
#[derive(Debug, Clone, serde::Serialize)]
pub struct WarmupStatus {
    pub ip: String,
    pub started_on: NaiveDate,
    pub day_index: i64,
    pub cap: i64,
    pub sent: i64,
    pub delivered: i64,
    pub deferred: i64,
    pub bounced: i64,
    /// True once the ramp is complete and the final cap applies.
    pub graduated: bool,
}

pub struct WarmupScheduler {
    pool: PgPool,
    ip: String,
    schedule: Vec<u64>,
}

impl WarmupScheduler {
    /// Connects, runs migrations and registers the IP (start date = first use).
    pub async fn connect(database_url: &str, ip: &str, schedule: Vec<u64>) -> Result<Self, MtaError> {
        if schedule.is_empty() {
            return Err(MtaError::Config("warm-up schedule is empty".into()));
        }
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect(database_url)
            .await?;
        // Own bookkeeping table so this crate's migrations coexist with
        // mail-core's and mail-inbound's in the same database.
        let mut migrator = sqlx::migrate!("./migrations");
        migrator.dangerous_set_table_name("_mta_migrations");
        migrator.run(&pool).await?;
        sqlx::query("INSERT INTO mta_warmup_ips (ip) VALUES ($1) ON CONFLICT (ip) DO NOTHING")
            .bind(ip)
            .execute(&pool)
            .await?;
        Ok(WarmupScheduler {
            pool,
            ip: ip.to_owned(),
            schedule,
        })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    async fn day_index(&self) -> Result<(NaiveDate, i64), MtaError> {
        let row = sqlx::query("SELECT started_on FROM mta_warmup_ips WHERE ip = $1")
            .bind(&self.ip)
            .fetch_one(&self.pool)
            .await?;
        let started: NaiveDate = row.try_get("started_on")?;
        let today = Utc::now().date_naive();
        Ok((started, (today - started).num_days().max(0)))
    }

    fn cap_for(&self, day_index: i64) -> i64 {
        let idx = usize::try_from(day_index).unwrap_or(0).min(self.schedule.len() - 1);
        i64::try_from(self.schedule[idx]).unwrap_or(i64::MAX)
    }

    /// Atomically reserves `n` sends against today's cap.
    pub async fn try_reserve(&self, n: u32) -> Result<WarmupDecision, MtaError> {
        let (_, day_index) = self.day_index().await?;
        let cap = self.cap_for(day_index);
        let n = i64::from(n);
        sqlx::query(
            "INSERT INTO mta_warmup_daily (ip, day, day_index, cap) VALUES ($1, CURRENT_DATE, $2, $3) \
             ON CONFLICT (ip, day) DO UPDATE SET cap = EXCLUDED.cap, day_index = EXCLUDED.day_index",
        )
        .bind(&self.ip)
        .bind(day_index as i32)
        .bind(cap)
        .execute(&self.pool)
        .await?;
        let updated = sqlx::query(
            "UPDATE mta_warmup_daily SET sent = sent + $2, updated_at = now() \
             WHERE ip = $1 AND day = CURRENT_DATE AND sent + $2 <= cap RETURNING sent, cap",
        )
        .bind(&self.ip)
        .bind(n)
        .fetch_optional(&self.pool)
        .await?;
        match updated {
            Some(row) => {
                let sent: i64 = row.try_get("sent")?;
                let cap: i64 = row.try_get("cap")?;
                Ok(WarmupDecision::Allowed {
                    day_index,
                    cap,
                    remaining: cap - sent,
                })
            }
            None => {
                let row = sqlx::query("SELECT sent FROM mta_warmup_daily WHERE ip = $1 AND day = CURRENT_DATE")
                    .bind(&self.ip)
                    .fetch_one(&self.pool)
                    .await?;
                let sent: i64 = row.try_get("sent")?;
                Ok(WarmupDecision::Denied { day_index, cap, sent })
            }
        }
    }

    /// Records outcomes. Deferred sends give their reservation back, since
    /// they will be retried and must not eat today's quota twice.
    pub async fn record_outcome(&self, delivered: u32, deferred: u32, bounced: u32) -> Result<(), MtaError> {
        sqlx::query(
            "UPDATE mta_warmup_daily SET delivered = delivered + $2, deferred = deferred + $3, \
             bounced = bounced + $4, sent = GREATEST(sent - $3, 0), updated_at = now() \
             WHERE ip = $1 AND day = CURRENT_DATE",
        )
        .bind(&self.ip)
        .bind(i64::from(delivered))
        .bind(i64::from(deferred))
        .bind(i64::from(bounced))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn status(&self) -> Result<WarmupStatus, MtaError> {
        let (started_on, day_index) = self.day_index().await?;
        let cap = self.cap_for(day_index);
        let row = sqlx::query(
            "SELECT sent, delivered, deferred, bounced FROM mta_warmup_daily WHERE ip = $1 AND day = CURRENT_DATE",
        )
        .bind(&self.ip)
        .fetch_optional(&self.pool)
        .await?;
        let (sent, delivered, deferred, bounced) = match row {
            Some(r) => (
                r.try_get::<i64, _>("sent")?,
                r.try_get::<i64, _>("delivered")?,
                r.try_get::<i64, _>("deferred")?,
                r.try_get::<i64, _>("bounced")?,
            ),
            None => (0, 0, 0, 0),
        };
        Ok(WarmupStatus {
            ip: self.ip.clone(),
            started_on,
            day_index,
            cap,
            sent,
            delivered,
            deferred,
            bounced,
            graduated: usize::try_from(day_index).unwrap_or(0) >= self.schedule.len() - 1,
        })
    }
}
