//! Copied-key detection: is one Relay key suddenly being called from far
//! more places than it normally is? A busy real customer calls from a
//! steady handful of sources; a key pasted into several other agents shows
//! up from many more at once.
//!
//! A "source" is `(client IP truncated to /24 (IPv4) or /48 (IPv6), a hash
//! of the User-Agent family)`, recorded once per key per UTC day per
//! distinct source (`Store::record_key_source`) -- never a raw IP or UA.
//! A key's "normal" is the median of its own distinct-source count over the
//! last 7 days (minimum 1, so a quiet key isn't flagged by its first call of
//! a kind). It is flagged for today once `sources_today > max(3 * normal,
//! normal + 3)`.

use std::net::IpAddr;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use sha2::{Digest, Sha256};
use switchyard_core::ApiError;
use switchyard_store::{ApiKey, OutboxItem, Store};

/// `203.0.113.0/24` for IPv4, `2001:db8:abcd::/48` for IPv6. Anything that
/// doesn't parse (e.g. `oauth.rs::client_ip`'s `"unknown"` fallback) passes
/// through unchanged -- it is already not a raw address.
pub fn truncate_ip(ip: &str) -> String {
    match ip.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            let o = v4.octets();
            format!("{}.{}.{}.0/24", o[0], o[1], o[2])
        }
        Ok(IpAddr::V6(v6)) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}::/48", s[0], s[1], s[2])
        }
        Err(_) => ip.to_string(),
    }
}

/// A hash of the UA "family" -- the product token up to the first `/` or
/// space (`Mozilla`, `python-requests`, `node`, `claude-cli`, ...), never the
/// raw header. Missing/empty UAs all hash to the same `"none"` family.
pub fn ua_family_hash(user_agent: Option<&str>) -> String {
    let ua = user_agent.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("none");
    let end = ua.find(['/', ' ']).unwrap_or(ua.len());
    let family = &ua[..end];
    let mut hasher = Sha256::new();
    hasher.update(family.as_bytes());
    hex::encode(hasher.finalize())[..16].to_string()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpreadStatus {
    pub sources_today: i64,
    pub sources_7d_median: i64,
    pub spread_flagged: bool,
    /// `true` if the key is refused right now for this (either just paused
    /// by this call, or already paused from an earlier one).
    pub paused: bool,
}

/// Lower-median of an unsorted slice (even counts average the two middle
/// values, rounded down); `0` for an empty slice.
fn median(values: &[i64]) -> i64 {
    if values.is_empty() {
        return 0;
    }
    let mut v = values.to_vec();
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2
    }
}

async fn status_for(store: &dyn Store, key_public_id: &str, today: NaiveDate) -> Result<(i64, i64, bool), ApiError> {
    let history = store
        .key_source_counts(key_public_id, today - Duration::days(7), today)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let sources_today = *history.get(&today).unwrap_or(&0);
    let prior: Vec<i64> = (1..=7).map(|d| *history.get(&(today - Duration::days(d))).unwrap_or(&0)).collect();
    let normal = median(&prior).max(1);
    let threshold = (normal * 3).max(normal + 3);
    Ok((sources_today, normal, sources_today > threshold))
}

pub struct SpreadDetector;

impl SpreadDetector {
    /// Read-only status for display (the keys list, `sy keys ls`): no write,
    /// so looking at a key never itself counts as a new source for it.
    pub async fn peek(store: &dyn Store, key: &ApiKey, now: DateTime<Utc>) -> Result<SpreadStatus, ApiError> {
        let (sources_today, normal, flagged) = status_for(store, &key.public_id, now.date_naive()).await?;
        Ok(SpreadStatus { sources_today, sources_7d_median: normal, spread_flagged: flagged, paused: key.spread_paused_at.is_some() })
    }

    /// Record this request's source for `key` today, then decide whether it
    /// is spread-flagged. Call once per authenticated request for a stored
    /// Relay key (not the synthetic per-token key an OAuth grant resolves
    /// to) -- every surface (tool calls, MCP, the CLI, the dashboard API)
    /// goes through `principal::authenticate`, so this is the one
    /// chokepoint that sees a copied key no matter where it is used from.
    ///
    /// When `key.auto_pause_on_spread` is set and today is newly flagged,
    /// pauses the key (`ApiKey::spread_paused_at`) until the owner clears it.
    /// The first flag of a UTC day also queues a durable alert event
    /// (`key_spread_alert`, delivered by `OutboxWorker`) -- Toolgate has no
    /// generic owner-notification mail path (only Scribase magic-link OTP
    /// relay, see `switchyard_auth::identity`), so this is the fallback the
    /// spec calls for: write the alert into the existing event/audit log.
    pub async fn record_and_check(store: &dyn Store, key: &ApiKey, ip_bucket: &str, ua_hash: &str, now: DateTime<Utc>) -> Result<SpreadStatus, ApiError> {
        let today = now.date_naive();
        store.record_key_source(&key.public_id, today, ip_bucket, ua_hash, now).await.map_err(|e| ApiError::internal(e.to_string()))?;
        let (sources_today, normal, flagged) = status_for(store, &key.public_id, today).await?;
        let mut paused = key.spread_paused_at.is_some();
        if flagged {
            if key.auto_pause_on_spread && !paused {
                let mut updated = key.clone();
                updated.spread_paused_at = Some(now);
                store.update_api_key(updated).await.map_err(|e| ApiError::internal(e.to_string()))?;
                paused = true;
            }
            let newly_flagged_today = store.mark_spread_flag_once(&key.public_id, today, now).await.map_err(|e| ApiError::internal(e.to_string()))?;
            if newly_flagged_today {
                let item = OutboxItem::new(
                    switchyard_core::new_id("evt"),
                    "key_spread_alert",
                    serde_json::json!({
                        "key_public_id": key.public_id,
                        "project_id": key.project_id,
                        "day": today.to_string(),
                        "sources_today": sources_today,
                        "sources_7d_median": normal,
                        "auto_paused": paused,
                    }),
                    now,
                );
                // Best-effort: never let a failed alert enqueue block the
                // call this detection runs alongside.
                if let Err(e) = store.enqueue_outbox(item).await {
                    tracing::warn!(error = %e, key = %key.public_id, "could not queue the copied-key alert event");
                }
            }
        }
        Ok(SpreadStatus { sources_today, sources_7d_median: normal, spread_flagged: flagged, paused })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use switchyard_store::MemStore;

    fn key(public_id: &str, auto_pause: bool) -> ApiKey {
        ApiKey {
            public_id: public_id.into(),
            project_id: "prj".into(),
            description: String::new(),
            scopes: vec![],
            tool_allow: None,
            per_key_daily_cap_micros: None,
            extra_projects: vec![],
            revoked_at: None,
            auto_pause_on_spread: auto_pause,
            spread_paused_at: None,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn truncate_ip_masks_to_24_and_48() {
        assert_eq!(truncate_ip("203.0.113.42"), "203.0.113.0/24");
        assert_eq!(truncate_ip("2001:db8:abcd:1234::1"), "2001:db8:abcd::/48");
        assert_eq!(truncate_ip("unknown"), "unknown");
    }

    #[test]
    fn ua_family_hash_is_stable_and_groups_versions() {
        let a = ua_family_hash(Some("python-requests/2.31.0"));
        let b = ua_family_hash(Some("python-requests/2.32.5 extra tokens"));
        let c = ua_family_hash(Some("node-fetch/1.0"));
        assert_eq!(a, b, "same family, different version, should hash the same");
        assert_ne!(a, c);
        assert_eq!(ua_family_hash(None), ua_family_hash(Some("  ")), "missing and blank UAs share a family");
    }

    async fn seed_day(store: &MemStore, key: &str, day: NaiveDate, n: i64) {
        let now = Utc::now();
        for i in 0..n {
            store.record_key_source(key, day, &format!("1.2.{i}.0/24"), "ua", now).await.unwrap();
        }
    }

    #[tokio::test]
    async fn quiet_key_is_not_flagged_by_its_first_handful_of_sources() {
        let store = MemStore::new();
        let k = key("kkkkkkkkkkkk", false);
        let now = Utc::now();
        let status = SpreadDetector::record_and_check(&store, &k, "1.2.3.0/24", "ua", now).await.unwrap();
        assert!(!status.spread_flagged);
        assert_eq!(status.sources_today, 1);
    }

    #[tokio::test]
    async fn key_with_steady_history_is_flagged_once_it_blows_past_normal() {
        let store = MemStore::new();
        let k = key("kkkkkkkkkkkk", false);
        let now = Utc::now();
        let today = now.date_naive();
        // A steady normal of 2 distinct sources/day for the past 7 days.
        for d in 1..=7 {
            seed_day(&store, &k.public_id, today - Duration::days(d), 2).await;
        }
        // Today: push past max(3*2, 2+3) = 6 -- the 7th distinct source flags it.
        for i in 0..6 {
            let status = SpreadDetector::record_and_check(&store, &k, &format!("9.9.{i}.0/24"), "ua", now).await.unwrap();
            assert!(!status.spread_flagged, "source #{} should not flag yet", i + 1);
        }
        let status = SpreadDetector::record_and_check(&store, &k, "9.9.99.0/24", "ua", now).await.unwrap();
        assert!(status.spread_flagged);
        assert_eq!(status.sources_7d_median, 2);
        assert!(!status.paused, "auto_pause_on_spread was never set");
    }

    #[tokio::test]
    async fn auto_pause_blocks_once_flagged_and_clearing_lifts_it() {
        let store = MemStore::new();
        let k = key("kkkkkkkkkkkk", true);
        // record_and_check persists the pause via `update_api_key`, which
        // requires the key to already exist, exactly as it does in the real
        // flow (principal::authenticate always reads a key the account API
        // already inserted).
        store.insert_api_key(k.clone()).await.unwrap();
        let now = Utc::now();
        let today = now.date_naive();
        for d in 1..=7 {
            seed_day(&store, &k.public_id, today - Duration::days(d), 1).await;
        }
        // normal = 1, threshold = max(3, 4) = 4; the 5th source today flags+pauses.
        for i in 0..4 {
            SpreadDetector::record_and_check(&store, &k, &format!("5.5.{i}.0/24"), "ua", now).await.unwrap();
        }
        let status = SpreadDetector::record_and_check(&store, &k, "5.5.50.0/24", "ua", now).await.unwrap();
        assert!(status.spread_flagged);
        assert!(status.paused, "auto_pause_on_spread should pause the key the moment it is flagged");

        let stored = store.get_api_key(&k.public_id).await.unwrap().unwrap();
        assert!(stored.spread_paused_at.is_some(), "the pause is persisted on the stored key");

        // A later request re-reads the key (as `principal::authenticate`
        // does) and sees it already paused, even from a source that alone
        // would not flag it.
        let status = SpreadDetector::record_and_check(&store, &stored, "5.5.60.0/24", "ua", now).await.unwrap();
        assert!(status.paused, "a fresh read of the key still shows it paused");

        // Clearing the pause (the owner's API route calls `update_api_key`
        // directly) lifts it until flagged again.
        let mut cleared = stored;
        cleared.spread_paused_at = None;
        store.update_api_key(cleared.clone()).await.unwrap();
        let peeked = SpreadDetector::peek(&store, &cleared, now).await.unwrap();
        assert!(!peeked.paused);
    }

    #[tokio::test]
    async fn one_alert_event_queued_per_flagged_day() {
        let store = MemStore::new();
        let k = key("kkkkkkkkkkkk", false);
        let now = Utc::now();
        let today = now.date_naive();
        for d in 1..=7 {
            seed_day(&store, &k.public_id, today - Duration::days(d), 1).await;
        }
        for i in 0..5 {
            SpreadDetector::record_and_check(&store, &k, &format!("7.7.{i}.0/24"), "ua", now).await.unwrap();
        }
        assert_eq!(store.outbox_len(), 1, "only the first flag of the day should queue an alert");
        SpreadDetector::record_and_check(&store, &k, "7.7.70.0/24", "ua", now).await.unwrap();
        assert_eq!(store.outbox_len(), 1, "still flagged the same day: no second alert");
    }
}
