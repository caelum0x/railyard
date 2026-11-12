//! Small in-process sliding-window limiter for unauthenticated endpoints
//! (`POST /oauth/register`). One window per caller address plus one global
//! window; nothing persists, which is fine for a single-process service
//! behind Caddy.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// At most `max` hits per `window`.
pub struct WindowLimit {
    pub max: usize,
    pub window: Duration,
}

pub struct SlidingLimiter {
    per_key: WindowLimit,
    global: WindowLimit,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    per_key: HashMap<String, VecDeque<Instant>>,
    global: VecDeque<Instant>,
}

/// Dynamic client registration: an MCP client registers once per install,
/// so 10 per address per 10 minutes is generous for people and tight for
/// scripts; the global cap bounds the table whatever the source.
pub const REGISTER_PER_ADDRESS: WindowLimit = WindowLimit {
    max: 10,
    window: Duration::from_secs(600),
};
pub const REGISTER_GLOBAL: WindowLimit = WindowLimit {
    max: 200,
    window: Duration::from_secs(3600),
};

fn prune(q: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while q.front().is_some_and(|t| now.duration_since(*t) >= window) {
        q.pop_front();
    }
}

fn retry_after(q: &VecDeque<Instant>, now: Instant, window: Duration) -> Duration {
    q.front()
        .map(|t| window.saturating_sub(now.duration_since(*t)))
        .unwrap_or(window)
        .max(Duration::from_secs(1))
}

impl SlidingLimiter {
    pub fn new(per_key: WindowLimit, global: WindowLimit) -> Self {
        SlidingLimiter {
            per_key,
            global,
            inner: Mutex::new(Inner::default()),
        }
    }

    /// Record one hit for `key`; `Err(retry_after)` when either window is full.
    pub fn hit(&self, key: &str) -> Result<(), Duration> {
        let now = Instant::now();
        let mut guard = self.inner.lock().expect("limiter poisoned");
        let inner = &mut *guard;
        prune(&mut inner.global, now, self.global.window);
        if inner.global.len() >= self.global.max {
            return Err(retry_after(&inner.global, now, self.global.window));
        }
        // Keep the map bounded: drop addresses whose window emptied.
        let window = self.per_key.window;
        inner.per_key.retain(|_, q| {
            prune(q, now, window);
            !q.is_empty()
        });
        let q = inner.per_key.entry(key.to_string()).or_default();
        if q.len() >= self.per_key.max {
            return Err(retry_after(q, now, self.per_key.window));
        }
        q.push_back(now);
        inner.global.push_back(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_key_then_global() {
        let l = SlidingLimiter::new(
            WindowLimit {
                max: 2,
                window: Duration::from_secs(60),
            },
            WindowLimit {
                max: 3,
                window: Duration::from_secs(60),
            },
        );
        assert!(l.hit("a").is_ok());
        assert!(l.hit("a").is_ok());
        assert!(
            l.hit("a").is_err(),
            "third hit from a is over the per-address window"
        );
        assert!(l.hit("b").is_ok());
        assert!(
            l.hit("c").is_err(),
            "fourth hit overall is over the global window"
        );
    }
}
