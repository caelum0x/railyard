//! Connection counting, per-IP rate limiting and (optional) greylisting.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct IpState {
    open: usize,
    recent: VecDeque<Instant>,
}

/// Shared limiter for the whole listener.
pub struct Limits {
    max_total: usize,
    max_per_ip: usize,
    rate_per_minute: u32,
    total: Mutex<usize>,
    ips: Mutex<HashMap<IpAddr, IpState>>,
    greylist: Mutex<HashMap<(IpAddr, String, String), Instant>>,
    greylist_delay: Duration,
}

/// Why a new connection was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    TooManyTotal,
    TooManyFromIp,
    RateExceeded,
}

/// Decrements the counters when dropped.
pub struct ConnectionTicket {
    limits: Arc<Limits>,
    ip: IpAddr,
}

impl Drop for ConnectionTicket {
    fn drop(&mut self) {
        self.limits.release(self.ip);
    }
}

impl Limits {
    pub fn new(max_total: usize, max_per_ip: usize, rate_per_minute: u32, greylist_delay: Duration) -> Self {
        Limits {
            max_total,
            max_per_ip,
            rate_per_minute,
            total: Mutex::new(0),
            ips: Mutex::new(HashMap::new()),
            greylist: Mutex::new(HashMap::new()),
            greylist_delay,
        }
    }

    /// Admits a connection or says why not.
    pub fn admit(self: &Arc<Self>, ip: IpAddr) -> Result<ConnectionTicket, Refusal> {
        let mut total = match self.total.lock() {
            Ok(t) => t,
            Err(p) => p.into_inner(),
        };
        if *total >= self.max_total {
            return Err(Refusal::TooManyTotal);
        }
        let mut ips = match self.ips.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        let state = ips.entry(ip).or_default();
        if state.open >= self.max_per_ip {
            return Err(Refusal::TooManyFromIp);
        }
        let now = Instant::now();
        let cutoff = now - Duration::from_secs(60);
        while state.recent.front().is_some_and(|&t| t < cutoff) {
            state.recent.pop_front();
        }
        if state.recent.len() >= self.rate_per_minute as usize {
            return Err(Refusal::RateExceeded);
        }
        state.recent.push_back(now);
        state.open += 1;
        *total += 1;
        Ok(ConnectionTicket {
            limits: Arc::clone(self),
            ip,
        })
    }

    fn release(&self, ip: IpAddr) {
        if let Ok(mut total) = self.total.lock() {
            *total = total.saturating_sub(1);
        }
        if let Ok(mut ips) = self.ips.lock() {
            if let Some(state) = ips.get_mut(&ip) {
                state.open = state.open.saturating_sub(1);
                if state.open == 0 && state.recent.is_empty() {
                    ips.remove(&ip);
                }
            }
        }
    }

    /// Greylisting (RFC-less folklore, off by default): the first attempt for
    /// a new (ip, sender, recipient) triplet is deferred with 450 and admitted
    /// once `delay` has passed. Returns `true` when the triplet must wait.
    pub fn greylist_should_defer(&self, ip: IpAddr, sender: &str, rcpt: &str) -> bool {
        let key = (ip, sender.to_lowercase(), rcpt.to_lowercase());
        let mut map = match self.greylist.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        let now = Instant::now();
        if map.len() > 100_000 {
            map.retain(|_, first| now.duration_since(*first) < Duration::from_secs(86_400));
        }
        match map.get(&key) {
            Some(first) => now.duration_since(*first) < self.greylist_delay,
            None => {
                map.insert(key, now);
                true
            }
        }
    }
}
