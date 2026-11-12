//! Idle connection reuse per destination domain.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use crate::client::SmtpConnection;

/// Keeps idle sessions so consecutive messages to a domain share a connection.
pub struct ConnectionPool {
    idle: Mutex<HashMap<String, Vec<SmtpConnection>>>,
    idle_ttl: Duration,
}

impl ConnectionPool {
    pub fn new(idle_ttl: Duration) -> Self {
        ConnectionPool {
            idle: Mutex::new(HashMap::new()),
            idle_ttl,
        }
    }

    /// Takes a reusable idle session for `domain`, closing any that expired.
    pub fn take(&self, domain: &str, max_messages: u32) -> Option<SmtpConnection> {
        let mut map = match self.idle.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        let list = map.get_mut(domain)?;
        let mut picked = None;
        let mut expired = Vec::new();
        while let Some(conn) = list.pop() {
            if conn.is_reusable(self.idle_ttl, max_messages) {
                picked = Some(conn);
                break;
            }
            expired.push(conn);
        }
        if list.is_empty() {
            map.remove(domain);
        }
        drop(map);
        for conn in expired {
            tokio::spawn(conn.quit());
        }
        picked
    }

    /// Returns a session to the pool, or closes it when it cannot be reused.
    pub fn put(&self, domain: &str, conn: SmtpConnection, max_messages: u32, max_idle: usize) {
        if !conn.is_reusable(self.idle_ttl, max_messages) {
            tokio::spawn(conn.quit());
            return;
        }
        let mut map = match self.idle.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        let list = map.entry(domain.to_owned()).or_default();
        if list.len() >= max_idle {
            drop(map);
            tokio::spawn(conn.quit());
            return;
        }
        list.push(conn);
    }

    /// Closes every idle session (shutdown).
    pub fn drain(&self) {
        let mut map = match self.idle.lock() {
            Ok(m) => m,
            Err(p) => p.into_inner(),
        };
        for (_, list) in map.drain() {
            for conn in list {
                tokio::spawn(conn.quit());
            }
        }
    }
}
