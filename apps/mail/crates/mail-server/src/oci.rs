//! OCI Email Delivery control plane, as used by the API process: onboard a
//! customer domain (OCI email domain + DKIM + approved senders) and turn the
//! result into the Resend-shaped `records[]` the customer publishes, plus the
//! suppression mirror that copies OCI's hard bounces / complaints onto our
//! global list on a schedule.
//!
//! | Var | Meaning | Default |
//! |---|---|---|
//! | `OCI_ONBOARDING` | `on` enables everything here (credentials: `OCI_*` or `~/.oci/config`) | off |
//! | `OCI_DKIM_SELECTOR` | selector for OCI-managed DKIM keys we create | `scribase-oci` |
//! | `OCI_CUSTOM_RETURN_PATH` | `on` also registers `<return_path>.<domain>` as an OCI return path (one more CNAME) | off |
//! | `OCI_SUPPRESSION_SYNC_SECS` | mirror interval; `0` disables | `900` |
//! | `DMARC_RUA` | `rua=` address in the DMARC record we hand out | `dmarc@<PUBLIC_BOUNCE_DOMAIN or scribase.com>` |

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use mail_core::model::{DnsRecord, Domain};
use mail_core::{dns, CoreConfig, PgStore};
use mail_oci::{
    onboard_domain, sync_suppressions, DomainOnboarding, OciClient, OciError, Suppression,
    SuppressionMirror,
};

use crate::env;

/// `mail_settings` key holding the last successful mirror run (RFC 3339).
pub const SYNC_SINCE_KEY: &str = "oci_suppression_sync_since";
/// Re-fetch this much before the last run so a slow OCI write is not missed.
const SYNC_OVERLAP_MINUTES: i64 = 10;

pub struct Oci {
    pub client: OciClient,
    pub dkim_selector: String,
    pub custom_return_path: bool,
    pub dmarc_rua: String,
    pub sync_interval: Duration,
}

impl Oci {
    /// `None` unless `OCI_ONBOARDING=on`. Credentials are never read otherwise,
    /// so a developer machine with `~/.oci/config` does not talk to the tenancy.
    pub fn from_env(core: &CoreConfig) -> anyhow::Result<Option<Arc<Self>>> {
        if !env::flag("OCI_ONBOARDING") {
            tracing::info!("OCI onboarding disabled (OCI_ONBOARDING unset); domains get our own records only");
            return Ok(None);
        }
        let client = OciClient::from_env().map_err(|e| anyhow::anyhow!("OCI config: {e}"))?;
        let collector = core
            .bounce_domain
            .clone()
            .unwrap_or_else(|| "scribase.com".into());
        let oci = Arc::new(Oci {
            client,
            dkim_selector: env::or("OCI_DKIM_SELECTOR", "scribase-oci"),
            custom_return_path: env::flag("OCI_CUSTOM_RETURN_PATH"),
            dmarc_rua: env::or("DMARC_RUA", &format!("dmarc@{collector}")),
            sync_interval: Duration::from_secs(env::parse("OCI_SUPPRESSION_SYNC_SECS", 900u64)?),
        });
        tracing::info!(region = %oci.client.config().region, selector = %oci.dkim_selector, rua = %oci.dmarc_rua, sync_secs = oci.sync_interval.as_secs(), "OCI onboarding enabled");
        Ok(Some(oci))
    }

    /// Make OCI ready to relay for `domain` (idempotent) and approve `senders`.
    pub async fn onboard(
        &self,
        domain: &Domain,
        senders: &[String],
    ) -> Result<DomainOnboarding, OciError> {
        let own_txt = format!("v=DKIM1; k=rsa; p={}", domain.dkim_public_key_b64);
        onboard_domain(
            &self.client,
            &domain.name,
            &self.dkim_selector,
            senders,
            self.custom_return_path
                .then_some(domain.return_path.as_str()),
            Some((&domain.dkim_selector, &own_txt)),
            &self.dmarc_rua,
        )
        .await
    }

    /// OCI's customer records in our `records[]` shape (names relative to
    /// the domain, `@` for the apex), all `not_started`.
    pub fn records(domain: &Domain, onboarding: &DomainOnboarding) -> Vec<DnsRecord> {
        onboarding
            .dns
            .records
            .iter()
            .map(|r| {
                let name = dns::relative_name(&r.name, &domain.name);
                let kind = if name.contains("_domainkey") {
                    "DKIM"
                } else if name.starts_with("_dmarc") {
                    "DMARC"
                } else {
                    "SPF"
                };
                dns::record(kind, &name, &r.kind, r.value.clone(), None, Some(&r.purpose))
            })
            .collect()
    }
}

/// Closes the gap that blocked a real customer (SCR-14, 2026-12-12): domain
/// verification only ever (re-)approved senders reactively, the next time
/// `POST /domains/{id}/verify` ran *and* an email already existed in
/// `mail_emails` for that From address. The very first send from a brand
/// new address on an otherwise fully DNS-verified domain was therefore
/// always rejected by the relay with "not authorized", no matter how many
/// times the customer re-verified DNS. `enqueue`/`enqueue_raw` now call this
/// right before queuing, so the address is an OCI-approved sender before
/// the worker ever attempts to relay it.
#[async_trait]
impl mail_types::SenderApprover for Oci {
    async fn ensure_sender(&self, address: &str) {
        match self.client.ensure_approved_sender(address).await {
            Ok(s) => tracing::info!(address, id = %s.id, state = %s.lifecycle_state, "sender pre-approved on oci before send"),
            Err(e) => tracing::warn!(address, error = %e, "could not pre-approve sender on oci before send; relay will enforce and the send may be relay-rejected"),
        }
    }
}

/// Writes OCI suppressions onto `mail_global_suppressions`: the relay sees
/// bounces and complaints for every tenant, so its list protects everyone.
pub struct GlobalSuppressionMirror {
    pub store: PgStore,
}

fn reason_for(entry: &Suppression) -> &'static str {
    match entry
        .reason
        .as_deref()
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("HARDBOUNCE") => "hard_bounce",
        Some("COMPLAINT") => "complaint",
        Some("UNSUBSCRIBE") => "unsubscribe",
        Some("MANUAL") => "manual",
        Some("SOFTBOUNCE") => "soft_bounce",
        _ => "relay_suppression",
    }
}

#[async_trait]
impl SuppressionMirror for GlobalSuppressionMirror {
    async fn upsert(&self, entry: &Suppression) -> Result<bool, String> {
        let detail = format!(
            "oci {} {}",
            entry.id,
            entry.error_detail.clone().unwrap_or_default()
        );
        self.store
            .upsert_global_suppression(&entry.email_address, reason_for(entry), Some(detail.trim()))
            .await
            .map_err(|e| e.to_string())
    }
}

async fn last_sync(store: &PgStore) -> Option<DateTime<Utc>> {
    let raw = store.setting(SYNC_SINCE_KEY).await.ok().flatten()?;
    DateTime::parse_from_rfc3339(&raw)
        .ok()
        .map(|t| t.with_timezone(&Utc) - ChronoDuration::minutes(SYNC_OVERLAP_MINUTES))
}

/// Periodic mirror: first run at start-up, then every `sync_interval`.
/// `since` is the last successful run (minus an overlap) kept in `mail_settings`.
pub fn spawn_suppression_sync(oci: Arc<Oci>, store: PgStore) -> Option<tokio::task::JoinHandle<()>> {
    if oci.sync_interval.is_zero() {
        tracing::info!("OCI suppression sync disabled (OCI_SUPPRESSION_SYNC_SECS=0)");
        return None;
    }
    Some(tokio::spawn(async move {
        let mirror = GlobalSuppressionMirror {
            store: store.clone(),
        };
        let mut tick = tokio::time::interval(oci.sync_interval);
        loop {
            tick.tick().await;
            let since = last_sync(&store).await;
            let started = Utc::now();
            match sync_suppressions(&oci.client, &mirror, since).await {
                Ok(report) => {
                    tracing::info!(fetched = report.fetched, inserted = report.inserted, failed = report.failed, since = ?since.map(|t| t.to_rfc3339()), "OCI suppression mirror run");
                    if let Err(e) = store.set_setting(SYNC_SINCE_KEY, &started.to_rfc3339()).await {
                        tracing::warn!(error = %e, "could not record OCI sync time");
                    }
                }
                Err(e) => tracing::warn!(error = %e, "OCI suppression mirror failed; will retry"),
            }
        }
    }))
}
