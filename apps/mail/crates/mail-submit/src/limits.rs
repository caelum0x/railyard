//! Per-IP abuse limits: concurrent connections, connection rate, and AUTH
//! failure lockout. All in-memory; a restart forgives everyone.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Server-wide or per-IP concurrency ceiling.
    TooManyConnections,
    /// Connection rate for this IP exceeded.
    RateLimited,
    /// This IP failed AUTH too many times recently.
    LockedOut,
}

#[derive(Default)]
struct IpState {
    open: usize,
    /// Connection timestamps inside the last minute.
    recent: Vec<Instant>,
    auth_failures: Vec<Instant>,
    locked_until: Option<Instant>,
}

struct Inner {
    total_open: usize,
    by_ip: HashMap<IpAddr, IpState>,
}

/// Shared limiter; clone freely.
#[derive(Clone)]
pub struct Limits {
    max_total: usize,
    max_per_ip: usize,
    per_minute: u32,
    auth_failures: u32,
    lockout: Duration,
    inner: Arc<Mutex<Inner>>,
}

/// Held for the life of a session; releases the connection slot on drop.
pub struct ConnectionTicket {
    ip: IpAddr,
    limits: Limits,
}

impl Drop for ConnectionTicket {
    fn drop(&mut self) {
        let mut g = self.limits.lock();
        g.total_open = g.total_open.saturating_sub(1);
        if let Some(s) = g.by_ip.get_mut(&self.ip) {
            s.open = s.open.saturating_sub(1);
        }
    }
}

impl Limits {
    pub fn new(
        max_total: usize,
        max_per_ip: usize,
        per_minute: u32,
        auth_failures: u32,
        lockout: Duration,
    ) -> Self {
        Self {
            max_total,
            max_per_ip,
            per_minute,
            auth_failures: auth_failures.max(1),
            lockout,
            inner: Arc::new(Mutex::new(Inner {
                total_open: 0,
                by_ip: HashMap::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Try to admit a new connection from `ip`.
    pub fn admit(&self, ip: IpAddr) -> Result<ConnectionTicket, Refusal> {
        let now = Instant::now();
        let mut g = self.lock();
        if g.total_open >= self.max_total {
            return Err(Refusal::TooManyConnections);
        }
        let state = g.by_ip.entry(ip).or_default();
        if state.locked_until.is_some_and(|t| t > now) {
            return Err(Refusal::LockedOut);
        }
        if state.open >= self.max_per_ip {
            return Err(Refusal::TooManyConnections);
        }
        state.recent.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        if state.recent.len() >= self.per_minute as usize {
            return Err(Refusal::RateLimited);
        }
        state.recent.push(now);
        state.open += 1;
        g.total_open += 1;
        Ok(ConnectionTicket {
            ip,
            limits: self.clone(),
        })
    }

    /// Record a failed AUTH. Returns `true` when the IP is now locked out.
    pub fn record_auth_failure(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut g = self.lock();
        let state = g.by_ip.entry(ip).or_default();
        state
            .auth_failures
            .retain(|t| now.duration_since(*t) < self.lockout);
        state.auth_failures.push(now);
        if state.auth_failures.len() >= self.auth_failures as usize {
            state.locked_until = Some(now + self.lockout);
            state.auth_failures.clear();
            true
        } else {
            false
        }
    }

    /// A successful AUTH clears the failure counter.
    pub fn record_auth_success(&self, ip: IpAddr) {
        let mut g = self.lock();
        if let Some(s) = g.by_ip.get_mut(&ip) {
            s.auth_failures.clear();
        }
    }

    /// Is `ip` currently locked out?
    pub fn is_locked_out(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let g = self.lock();
        g.by_ip
            .get(&ip)
            .and_then(|s| s.locked_until)
            .is_some_and(|t| t > now)
    }

    /// Drop idle per-IP entries so the map does not grow forever.
    pub fn sweep(&self) {
        let now = Instant::now();
        let mut g = self.lock();
        g.by_ip.retain(|_, s| {
            s.open > 0
                || s.locked_until.is_some_and(|t| t > now)
                || s.recent.iter().any(|t| now.duration_since(*t) < Duration::from_secs(60))
                || s.auth_failures.iter().any(|t| now.duration_since(*t) < self.lockout)
        });
    }
}
