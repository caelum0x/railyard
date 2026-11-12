//! Fixed hourly windows in `auth_rate_limits`. One upsert per hit.

use sqlx::PgPool;
use time::OffsetDateTime;

use crate::error::AuthError;

const WINDOW_SECS: i64 = 3600;
/// Roughly one in this many hits also sweeps windows older than two hours.
const SWEEP_EVERY: u32 = 50;

#[derive(Debug, sqlx::FromRow)]
struct Counter {
    count: i32,
    window_start: OffsetDateTime,
}

/// Count a hit against `bucket`; error with `RateLimited` once `limit` is
/// exceeded within the current hour.
pub async fn hit(pool: &PgPool, bucket: &str, limit: i64) -> Result<(), AuthError> {
    let counter = sqlx::query_as::<_, Counter>(
        "INSERT INTO auth_rate_limits (bucket, window_start, count)
         VALUES ($1, date_trunc('hour', now()), 1)
         ON CONFLICT (bucket, window_start) DO UPDATE SET count = auth_rate_limits.count + 1
         RETURNING count, window_start",
    )
    .bind(bucket)
    .fetch_one(pool)
    .await?;

    maybe_sweep(pool).await;

    if i64::from(counter.count) > limit {
        let window_end = counter.window_start.unix_timestamp() + WINDOW_SECS;
        let retry_after_secs = (window_end - OffsetDateTime::now_utc().unix_timestamp()).max(1);
        tracing::info!(bucket, count = counter.count, limit, "rate limit exceeded");
        return Err(AuthError::RateLimited { retry_after_secs });
    }
    Ok(())
}

pub fn email_bucket(project_id: uuid::Uuid, email: &str) -> String {
    format!("email:{project_id}:{email}")
}

pub fn ip_bucket(ip: &str) -> String {
    format!("ip:{ip}")
}

async fn maybe_sweep(pool: &PgPool) {
    if !rand::random_ratio(1, SWEEP_EVERY) {
        return;
    }
    let result =
        sqlx::query("DELETE FROM auth_rate_limits WHERE window_start < now() - interval '2 hours'")
            .execute(pool)
            .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "rate limit sweep failed");
    }
}
