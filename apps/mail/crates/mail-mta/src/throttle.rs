//! Per-destination-domain concurrency, pacing and hourly caps.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::config::ProviderProfile;

struct DomainState {
    connections: Arc<Semaphore>,
    recent_sends: Mutex<VecDeque<Instant>>,
    last_send: Mutex<Option<Instant>>,
}

/// Tracks limits for every destination domain seen so far.
#[derive(Default)]
pub struct DomainLimiter {
    domains: Mutex<HashMap<String, Arc<DomainState>>>,
}

/// Holding this keeps one connection slot for the domain.
pub struct DomainPermit {
    _permit: OwnedSemaphorePermit,
}

impl DomainLimiter {
    fn state(&self, domain: &str, profile: &ProviderProfile) -> Arc<DomainState> {
        let mut map = match self.domains.lock() {
            Ok(m) => m,
            Err(poisoned) => poisoned.into_inner(),
        };
        map.entry(domain.to_owned())
            .or_insert_with(|| {
                Arc::new(DomainState {
                    connections: Arc::new(Semaphore::new(profile.max_connections.max(1))),
                    recent_sends: Mutex::new(VecDeque::new()),
                    last_send: Mutex::new(None),
                })
            })
            .clone()
    }

    /// Waits for a connection slot for `domain`.
    pub async fn acquire(&self, domain: &str, profile: &ProviderProfile) -> DomainPermit {
        let state = self.state(domain, profile);
        let permit = match state.connections.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_closed) => {
                // The semaphore is never closed; fall back to an unlimited one.
                let fresh = Arc::new(Semaphore::new(1));
                fresh
                    .acquire_owned()
                    .await
                    .expect("fresh semaphore cannot be closed")
            }
        };
        DomainPermit { _permit: permit }
    }

    /// Returns how many of `wanted` messages fit under the hourly cap now.
    pub fn hourly_allowance(&self, domain: &str, profile: &ProviderProfile, wanted: usize) -> usize {
        let Some(cap) = profile.max_per_hour else {
            return wanted;
        };
        let state = self.state(domain, profile);
        let mut recent = match state.recent_sends.lock() {
            Ok(r) => r,
            Err(p) => p.into_inner(),
        };
        let cutoff = Instant::now() - Duration::from_secs(3600);
        while recent.front().is_some_and(|&t| t < cutoff) {
            recent.pop_front();
        }
        (cap as usize).saturating_sub(recent.len()).min(wanted)
    }

    /// Records `count` sends for the hourly window and pacing.
    pub fn note_sent(&self, domain: &str, profile: &ProviderProfile, count: usize) {
        let state = self.state(domain, profile);
        let now = Instant::now();
        let recent_guard = state.recent_sends.lock();
        if let Ok(mut recent) = recent_guard {
            for _ in 0..count {
                recent.push_back(now);
            }
        }
        let last_guard = state.last_send.lock();
        if let Ok(mut last) = last_guard {
            *last = Some(now);
        }
    }

    /// Sleeps until the profile's minimum interval since the last send has passed.
    pub async fn pace(&self, domain: &str, profile: &ProviderProfile) {
        let interval = profile.min_send_interval();
        if interval.is_zero() {
            return;
        }
        let state = self.state(domain, profile);
        let wait = state
            .last_send
            .lock()
            .ok()
            .and_then(|l| *l)
            .and_then(|last| interval.checked_sub(last.elapsed()));
        if let Some(wait) = wait {
            tokio::time::sleep(wait).await;
        }
    }
}
