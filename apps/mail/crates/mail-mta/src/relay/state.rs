//! Per-relay health and daily quota bookkeeping.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{NaiveDate, Utc};
use serde::Serialize;

#[derive(Debug, Default)]
struct Inner {
    consecutive_failures: u32,
    unhealthy_until: Option<Instant>,
    last_error: Option<String>,
    last_ok_at: Option<Instant>,
    day: Option<NaiveDate>,
    sent_today: u64,
    /// Set when the relay itself said "quota exceeded" for the day.
    quota_exhausted_until: Option<Instant>,
}

/// Snapshot for status pages and logs.
#[derive(Debug, Clone, Serialize)]
pub struct RelayHealth {
    pub name: String,
    pub healthy: bool,
    pub consecutive_failures: u32,
    pub backoff_remaining_secs: u64,
    pub last_error: Option<String>,
    pub sent_today: u64,
    pub daily_quota: Option<u64>,
    pub quota_exhausted: bool,
}

pub struct RelayState {
    inner: Mutex<Inner>,
}

impl Default for RelayState {
    fn default() -> Self {
        RelayState {
            inner: Mutex::new(Inner::default()),
        }
    }
}

impl RelayState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    fn roll_day(inner: &mut Inner) {
        let today = Utc::now().date_naive();
        if inner.day != Some(today) {
            inner.day = Some(today);
            inner.sent_today = 0;
            inner.quota_exhausted_until = None;
        }
    }

    /// Reserves `n` recipients against `quota`; `false` leaves the counter untouched.
    pub fn reserve(&self, n: u64, quota: Option<u64>) -> bool {
        let mut g = self.lock();
        Self::roll_day(&mut g);
        if let Some(until) = g.quota_exhausted_until {
            if Instant::now() < until {
                return false;
            }
        }
        if let Some(q) = quota {
            if g.sent_today + n > q {
                return false;
            }
        }
        g.sent_today += n;
        true
    }

    /// Gives back a reservation after a relay-level failure (nothing was sent).
    pub fn release(&self, n: u64) {
        let mut g = self.lock();
        g.sent_today = g.sent_today.saturating_sub(n);
    }

    /// The relay told us its own daily quota is used up: skip it until the
    /// next UTC day (or `retry_after`, whichever comes first).
    pub fn mark_quota_exhausted(&self, retry_after: Duration) {
        let mut g = self.lock();
        g.quota_exhausted_until = Some(Instant::now() + retry_after);
    }

    pub fn mark_success(&self) {
        let mut g = self.lock();
        g.consecutive_failures = 0;
        g.unhealthy_until = None;
        g.last_error = None;
        g.last_ok_at = Some(Instant::now());
    }

    /// Exponential back-off: `base * 2^(failures-1)` capped at `max`.
    pub fn mark_failure(&self, error: String, base: Duration, max: Duration) -> Duration {
        let mut g = self.lock();
        g.consecutive_failures = g.consecutive_failures.saturating_add(1);
        let factor = 1u32 << (g.consecutive_failures - 1).min(10);
        let backoff = base.saturating_mul(factor).min(max);
        g.unhealthy_until = Some(Instant::now() + backoff);
        g.last_error = Some(error);
        backoff
    }

    pub fn is_available(&self) -> bool {
        let g = self.lock();
        match g.unhealthy_until {
            Some(until) => Instant::now() >= until,
            None => true,
        }
    }

    pub fn is_unhealthy(&self) -> bool {
        self.lock().consecutive_failures > 0
    }

    pub fn snapshot(&self, name: &str, quota: Option<u64>) -> RelayHealth {
        let mut g = self.lock();
        Self::roll_day(&mut g);
        let now = Instant::now();
        let remaining = g.unhealthy_until.map(|u| u.saturating_duration_since(now)).unwrap_or_default();
        RelayHealth {
            name: name.to_owned(),
            healthy: g.consecutive_failures == 0,
            consecutive_failures: g.consecutive_failures,
            backoff_remaining_secs: remaining.as_secs(),
            last_error: g.last_error.clone(),
            sent_today: g.sent_today,
            daily_quota: quota,
            quota_exhausted: g.quota_exhausted_until.is_some_and(|u| now < u) || quota.is_some_and(|q| g.sent_today >= q),
        }
    }
}
