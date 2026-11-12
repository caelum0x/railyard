//! Inbound feedback: `mail-inbound`'s HTTPS ingest (`POST /inbound/raw`, fed
//! by the Cloudflare Email Worker) runs inside this process, and its sink
//! turns DSNs and ARF complaints into `mail_core::record_inbound_event`
//! calls, so bounces and complaints update the email, the suppression lists
//! and fire the account's webhooks.

use std::net::SocketAddr;
use std::sync::Arc;

use async_trait::async_trait;
use mail_core::{record_inbound_event, InboundDetail, InboundEventKind};
use mail_inbound::{
    BounceDetail, ComplaintDetail, HttpIngest, InboundConfig, InboundSink, IngestConfig,
    ReceivedMessage,
};
use sqlx::PgPool;
use uuid::Uuid;

/// `InboundSink` over mail-core's event log.
pub struct CoreInboundSink {
    pool: PgPool,
}

impl CoreInboundSink {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// VERP ids are the email UUID (`bounces+<uuid>@…`).
fn email_id(id: &str) -> Option<Uuid> {
    Uuid::parse_str(id.trim()).ok()
}

fn non_empty(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

/// SMTP reply class from an RFC 3463 status (`5.1.1` → 550, `4.x.x` → 450).
fn code_from_status(status: &str) -> Option<u16> {
    match status.trim().chars().next() {
        Some('5') => Some(550),
        Some('4') => Some(450),
        _ => None,
    }
}

async fn apply(pool: &PgPool, id: &str, kind: InboundEventKind, detail: InboundDetail) {
    let Some(email_id) = email_id(id) else {
        tracing::warn!(id, ?kind, "inbound report for a non-UUID mail id; ignored");
        return;
    };
    match record_inbound_event(pool, email_id, kind, detail).await {
        Ok(()) => tracing::info!(email = %email_id, ?kind, "inbound report applied"),
        Err(e) => tracing::warn!(email = %email_id, ?kind, error = %e, "inbound report not applied"),
    }
}

#[async_trait]
impl InboundSink for CoreInboundSink {
    async fn bounce(&self, id: &str, hard: bool, detail: BounceDetail) {
        let kind = if hard {
            InboundEventKind::Bounce
        } else {
            InboundEventKind::Delayed
        };
        let message = detail
            .diagnostic
            .clone()
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| format!("{} {}", detail.action, detail.status).trim().to_owned());
        apply(
            &self.pool,
            id,
            kind,
            InboundDetail {
                recipient: non_empty(detail.recipient),
                code: code_from_status(&detail.status),
                message,
            },
        )
        .await;
    }

    async fn complaint(&self, id: &str, detail: ComplaintDetail) {
        let message = format!(
            "{} complaint reported by {}",
            if detail.feedback_type.is_empty() { "abuse" } else { &detail.feedback_type },
            detail.reporter
        );
        apply(
            &self.pool,
            id,
            InboundEventKind::Complaint,
            InboundDetail {
                recipient: detail.original_rcpt_to.and_then(non_empty),
                code: None,
                message,
            },
        )
        .await;
    }

    async fn received(&self, msg: ReceivedMessage) {
        // Ordinary inbound mail is stored by mail-inbound; there is no
        // inbox product on top of it yet, so just leave a trace.
        tracing::info!(id = %msg.id, domain = %msg.domain, from = %msg.mail_from, to = ?msg.rcpt_to, subject = ?msg.subject, stored_at = ?msg.stored_at, "inbound message received");
    }
}

/// Start the HTTPS ingest when `INBOUND_HTTP_SECRET` / `INBOUND_HTTP_LISTEN`
/// are set (needs `INBOUND_DOMAINS`). Returns the bound address.
pub async fn spawn_http_ingest(pool: PgPool) -> anyhow::Result<Option<SocketAddr>> {
    if !IngestConfig::enabled_by_env() {
        tracing::info!("inbound HTTPS ingest disabled (INBOUND_HTTP_SECRET unset)");
        return Ok(None);
    }
    let inbound = InboundConfig::from_env().map_err(|e| anyhow::anyhow!("inbound config: {e}"))?;
    let ingest = IngestConfig::from_env().map_err(|e| anyhow::anyhow!("ingest config: {e}"))?;
    let sink: Arc<dyn InboundSink> = Arc::new(CoreInboundSink::new(pool));
    let server = HttpIngest::bind_standalone(inbound, ingest, sink)
        .await
        .map_err(|e| anyhow::anyhow!("binding inbound ingest: {e}"))?;
    let addr = server
        .local_addr()
        .map_err(|e| anyhow::anyhow!("inbound ingest address: {e}"))?;
    tokio::spawn(async move {
        if let Err(e) = server.run().await {
            tracing::error!(error = %e, "inbound HTTPS ingest stopped");
        }
    });
    Ok(Some(addr))
}
