//! What happens to a message after the final `.`: authentication, trace
//! headers, routing to bounce/complaint/report handlers or mailbox storage.

use std::net::IpAddr;
use std::sync::Arc;

use chrono::Utc;
use mail_parser::{Message, MessageParser};

use crate::arf::{self, ArfReport};
use crate::config::InboundConfig;
use crate::dmarc_report;
use crate::dsn;
use crate::error::InboundError;
use crate::route::Route;
use crate::sink::{AuthSummary, BounceDetail, ComplaintDetail, InboundSink, ReceivedMessage};
use crate::store::Store;
use crate::tlsrpt_in;
use crate::verify::Verifier;

#[derive(Debug, Clone)]
pub struct AcceptedRcpt {
    pub addr: String,
    pub route: Route,
    pub domain: String,
}

/// One transaction's envelope, from SMTP or from the HTTPS ingest.
#[derive(Debug, Clone)]
pub struct Transaction {
    /// Peer that handed us the message (SMTP client, or the HTTP caller).
    pub remote_ip: IpAddr,
    /// IP to evaluate SPF against; `None` when we were not the receiving MX
    /// (HTTPS ingest without a forwarded client IP) → SPF `none`.
    pub spf_ip: Option<IpAddr>,
    pub helo: String,
    pub tls: bool,
    pub mail_from: String,
    pub rcpts: Vec<AcceptedRcpt>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("storage failure: {0}")]
    Storage(#[from] InboundError),
}

pub struct Processor {
    cfg: Arc<InboundConfig>,
    verifier: Verifier,
    store: Store,
    sink: Arc<dyn InboundSink>,
}

fn kind_for(rcpts: &[AcceptedRcpt], is_arf: bool) -> &'static str {
    if is_arf {
        return "complaint";
    }
    let mut kind = "unparsed";
    for r in rcpts {
        kind = match (&r.route, kind) {
            (Route::Mailbox { .. } | Route::RoleAccount { .. }, _) => return "message",
            (Route::Bounce { .. }, _) => "bounce",
            (Route::DmarcReports, k) if k != "bounce" => "dmarc_report",
            (Route::TlsReports, k) if k != "bounce" && k != "dmarc_report" => "tlsrpt_report",
            (_, k) => k,
        };
    }
    kind
}

impl Processor {
    pub fn new(cfg: Arc<InboundConfig>, verifier: Verifier, store: Store, sink: Arc<dyn InboundSink>) -> Self {
        Processor {
            cfg,
            verifier,
            store,
            sink,
        }
    }

    fn trace_headers(&self, tx: &Transaction, id: &str, auth: &AuthSummary) -> Vec<u8> {
        let first_rcpt = tx.rcpts.first().map(|r| r.addr.as_str()).unwrap_or("");
        let with = if tx.tls { "ESMTPS" } else { "ESMTP" };
        format!(
            "{}\r\nReceived: from {} ([{}])\r\n\tby {} with {} id {}\r\n\tfor <{}>; {}\r\n",
            auth.header,
            tx.helo,
            tx.remote_ip,
            self.cfg.hostname,
            with,
            id,
            first_rcpt,
            Utc::now().to_rfc2822()
        )
        .into_bytes()
    }

    /// Authenticates, routes and stores. Returns the queue id for the 250 reply.
    pub async fn handle(&self, tx: &Transaction, body: Vec<u8>) -> Result<String, ProcessError> {
        let id = uuid::Uuid::new_v4().to_string();
        let auth = self.verifier.verify(&body, tx.spf_ip, &tx.helo, &tx.mail_from).await;
        let mut raw = self.trace_headers(tx, &id, &auth);
        raw.extend_from_slice(&body);

        let parsed = MessageParser::new().parse(&body);
        let is_arf = parsed.as_ref().is_some_and(arf::is_arf);
        let kind = kind_for(&tx.rcpts, is_arf);
        let mailbox_rcpts: Vec<String> = tx
            .rcpts
            .iter()
            .filter(|r| matches!(r.route, Route::Mailbox { .. } | Route::RoleAccount { .. }))
            .map(|r| r.addr.clone())
            .collect();
        let domain = tx.rcpts.first().map(|r| r.domain.clone()).unwrap_or_default();
        let message = ReceivedMessage {
            id: id.clone(),
            domain,
            mail_from: tx.mail_from.clone(),
            rcpt_to: if mailbox_rcpts.is_empty() {
                tx.rcpts.iter().map(|r| r.addr.clone()).collect()
            } else {
                mailbox_rcpts.clone()
            },
            remote_ip: tx.remote_ip,
            helo: tx.helo.clone(),
            tls: tx.tls,
            auth,
            from_header: parsed.as_ref().and_then(|m| m.from().and_then(|f| f.first().and_then(|a| a.address().map(str::to_owned)))),
            subject: parsed.as_ref().and_then(|m| m.subject().map(str::to_owned)),
            message_id: parsed.as_ref().and_then(|m| m.message_id().map(str::to_owned)),
            size: raw.len(),
            stored_at: None,
            raw,
        };
        let stored_at = self.store.store_message(&message, kind).await?;
        let message = ReceivedMessage { stored_at, ..message };
        tracing::info!(id, kind, spf = %message.auth.spf, dmarc = %message.auth.dmarc, dkim = ?message.auth.dkim, arc = %message.auth.arc, stored = ?message.stored_at, "message accepted");

        if is_arf {
            if let Some(m) = parsed.as_ref() {
                self.handle_complaint(tx, m).await?;
            }
        }
        for rcpt in &tx.rcpts {
            match &rcpt.route {
                Route::Bounce { id: mail_id } => {
                    if !is_arf {
                        self.handle_bounce(tx, mail_id, parsed.as_ref()).await?;
                    }
                }
                Route::DmarcReports => self.handle_dmarc(parsed.as_ref()).await?,
                Route::TlsReports => self.handle_tlsrpt(parsed.as_ref()).await?,
                Route::Mailbox { .. } | Route::RoleAccount { .. } => {}
            }
        }
        if !mailbox_rcpts.is_empty() && !is_arf {
            self.sink.received(message).await;
        }
        Ok(id)
    }

    async fn handle_bounce(&self, tx: &Transaction, mail_id: &str, parsed: Option<&Message<'_>>) -> Result<(), ProcessError> {
        let Some(message) = parsed else {
            let detail = BounceDetail::plain("failed", "unparseable bounce message", tx.remote_ip);
            self.store.store_bounce(mail_id, false, &detail).await?;
            self.sink.bounce(mail_id, false, detail).await;
            return Ok(());
        };
        match dsn::parse_dsn(message) {
            Ok(report) => {
                for r in report.recipients.iter().filter(|r| r.is_bounce()) {
                    let hard = r.is_hard();
                    let detail = BounceDetail {
                        recipient: r.final_recipient.clone(),
                        action: r.action.clone(),
                        status: r.status.clone(),
                        diagnostic: r.diagnostic_code.clone(),
                        remote_mta: r.remote_mta.clone(),
                        reporting_mta: report.reporting_mta.clone(),
                        reporter_ip: tx.remote_ip,
                    };
                    self.store.store_bounce(mail_id, hard, &detail).await?;
                    self.sink.bounce(mail_id, hard, detail).await;
                }
            }
            Err(e) => {
                tracing::warn!(mail_id, error = %e, "bounce is not RFC 3464; classifying from text");
                let (hard, text) = dsn::classify_plain_bounce(message);
                let detail = BounceDetail::plain(if hard { "failed" } else { "delayed" }, text, tx.remote_ip);
                self.store.store_bounce(mail_id, hard, &detail).await?;
                self.sink.bounce(mail_id, hard, detail).await;
            }
        }
        Ok(())
    }

    async fn handle_complaint(&self, tx: &Transaction, message: &Message<'_>) -> Result<(), ProcessError> {
        let report: ArfReport = match arf::parse_arf(message, &self.cfg.bounce_local_prefix) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "ARF report could not be parsed");
                return Ok(());
            }
        };
        let mail_id = report.mail_id.clone().or_else(|| {
            tx.rcpts.iter().find_map(|r| match &r.route {
                Route::Bounce { id } => Some(id.clone()),
                _ => None,
            })
        });
        let detail = ComplaintDetail {
            feedback_type: report.feedback_type.clone(),
            user_agent: report.user_agent.clone(),
            source_ip: report.source_ip.clone(),
            original_mail_from: report.original_mail_from.clone(),
            original_rcpt_to: report.original_rcpt_to.clone(),
            arrival_date: report.arrival_date.clone(),
            reported_domain: report.reported_domain.clone(),
            original_message_id: report.original_message_id.clone(),
            reporter: tx.mail_from.clone(),
        };
        self.store.store_complaint(mail_id.as_deref(), &detail, &report).await?;
        match mail_id {
            Some(id) => self.sink.complaint(&id, detail).await,
            None => tracing::warn!(?detail, "complaint without a recoverable mail id"),
        }
        Ok(())
    }

    async fn handle_dmarc(&self, parsed: Option<&Message<'_>>) -> Result<(), ProcessError> {
        let Some(message) = parsed else { return Ok(()) };
        match dmarc_report::extract_reports(message) {
            Ok(reports) => {
                for report in &reports {
                    let stats = report.stats();
                    tracing::info!(org = %report.org_name, domain = %report.domain, report_id = %report.report_id, rows = report.records.len(), total = stats.total, pass = stats.pass, fail = stats.fail, "DMARC aggregate report");
                    self.store.store_dmarc(report).await?;
                }
            }
            Err(e) => tracing::warn!(error = %e, "DMARC report could not be parsed"),
        }
        Ok(())
    }

    async fn handle_tlsrpt(&self, parsed: Option<&Message<'_>>) -> Result<(), ProcessError> {
        let Some(message) = parsed else { return Ok(()) };
        match tlsrpt_in::extract_reports(message) {
            Ok(reports) => {
                for report in &reports {
                    let (ok, failed) = report.totals();
                    tracing::info!(org = %report.organization_name, domain = ?report.domain(), report_id = %report.report_id, ok, failed, "TLS-RPT report");
                    self.store.store_tlsrpt(report).await?;
                }
            }
            Err(e) => tracing::warn!(error = %e, "TLS-RPT report could not be parsed"),
        }
        Ok(())
    }
}
