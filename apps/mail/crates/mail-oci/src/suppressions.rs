//! OCI keeps its own suppression list (hard bounces and complaints it sees
//! on our behalf, because the relay rewrites the envelope sender to its own
//! return path). We mirror it into ours so the product's suppression check
//! stays authoritative and the customer sees why an address is blocked.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::sync::Mutex;

use crate::client::{with_query, OciClient};
use crate::error::OciError;
use crate::models::{CreateSuppressionDetails, Suppression};

const BASE: &str = "/20170907";

/// Where mirrored suppressions go. `mail-core` implements this on its
/// suppression table; the trait keeps this crate free of database code.
#[async_trait]
pub trait SuppressionMirror: Send + Sync {
    /// Returns `true` when the entry was new to us.
    async fn upsert(&self, entry: &Suppression) -> Result<bool, String>;
}

/// Collects entries in memory (examples, dry runs).
#[derive(Default)]
pub struct MemoryMirror {
    pub entries: Mutex<Vec<Suppression>>,
}

#[async_trait]
impl SuppressionMirror for MemoryMirror {
    async fn upsert(&self, entry: &Suppression) -> Result<bool, String> {
        let mut list = self.entries.lock().map_err(|e| e.to_string())?;
        if list
            .iter()
            .any(|e| e.email_address.eq_ignore_ascii_case(&entry.email_address))
        {
            return Ok(false);
        }
        list.push(entry.clone());
        Ok(true)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SyncReport {
    pub fetched: usize,
    pub inserted: usize,
    pub failed: usize,
}

impl OciClient {
    /// Every suppression in the tenancy, optionally only those created since
    /// `since` (for incremental syncs).
    pub async fn list_suppressions(
        &self,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<Suppression>, OciError> {
        let since = since.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        let pq = with_query(
            &format!("{BASE}/suppressions"),
            &[
                ("compartmentId", Some(self.config().tenancy.as_str())),
                ("timeCreatedGreaterThanOrEqualTo", since.as_deref()),
                ("limit", Some("500")),
            ],
        );
        self.get_all(&self.email_host(), &pq).await
    }

    pub async fn get_suppression(&self, id: &str) -> Result<Suppression, OciError> {
        self.get_json(&self.email_host(), &format!("{BASE}/suppressions/{id}"))
            .await
    }

    /// Adds an address to OCI's list (e.g. when a customer unsubscribes with
    /// us, so the relay refuses it too).
    pub async fn create_suppression(&self, address: &str) -> Result<Suppression, OciError> {
        let body = CreateSuppressionDetails {
            compartment_id: &self.config().tenancy,
            email_address: address.trim(),
        };
        self.post_json(
            &self.email_host(),
            &format!("{BASE}/suppressions"),
            &body,
            None,
        )
        .await
    }

    pub async fn delete_suppression(&self, id: &str) -> Result<(), OciError> {
        self.delete(&self.email_host(), &format!("{BASE}/suppressions/{id}"))
            .await
    }
}

/// Pulls OCI's list and feeds every entry to `mirror`.
pub async fn sync_suppressions(
    client: &OciClient,
    mirror: &dyn SuppressionMirror,
    since: Option<DateTime<Utc>>,
) -> Result<SyncReport, OciError> {
    let entries = client.list_suppressions(since).await?;
    let mut report = SyncReport {
        fetched: entries.len(),
        ..SyncReport::default()
    };
    for entry in &entries {
        match mirror.upsert(entry).await {
            Ok(true) => report.inserted += 1,
            Ok(false) => {}
            Err(e) => {
                report.failed += 1;
                tracing::warn!(address = %entry.email_address, error = %e, "suppression mirror upsert failed");
            }
        }
    }
    tracing::info!(
        fetched = report.fetched,
        inserted = report.inserted,
        failed = report.failed,
        "oci suppression sync"
    );
    Ok(report)
}
