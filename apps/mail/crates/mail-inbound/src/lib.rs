//! Scribase Mail inbound MX.
//!
//! Independent implementation, written without reference to useSend or
//! Stalwart server source. A tokio SMTP server that accepts mail only for
//! configured domains (never an open relay), speaks STARTTLS, verifies
//! SPF/DKIM/DMARC/ARC with the `mail-auth` library, parses with
//! `mail-parser`, and routes by recipient: `bounces+<id>@` → RFC 3464 DSNs,
//! ARF (RFC 5965) complaints, `dmarc@` → aggregate XML reports,
//! `tls-rpt@` → RFC 8460 JSON reports, everything else → stored and handed
//! to an [`InboundSink`] as a received message.
//!
//! Configuration is read from `INBOUND_*` environment variables; see
//! [`config::InboundConfig::from_env`].

pub mod arf;
pub mod config;
pub mod dmarc_report;
pub mod dns_cache;
pub mod dsn;
pub mod error;
pub mod fields;
pub mod ingest;
pub mod limits;
pub mod process;
pub mod route;
pub mod server;
pub mod session;
pub mod sink;
pub mod store;
pub mod tls;
pub mod tlsrpt_in;
pub mod unpack;
pub mod verify;

pub use arf::ArfReport;
pub use config::{InboundConfig, Storage, TlsFiles};
pub use dmarc_report::{DmarcAggregate, DmarcRow, DmarcStats};
pub use dsn::{Dsn, DsnRecipient};
pub use error::{InboundError, ReportError};
pub use ingest::{HttpIngest, IngestConfig};
pub use route::{Route, RcptReject};
pub use server::InboundServer;
pub use sink::{AuthSummary, BounceDetail, ComplaintDetail, InboundSink, LoggingSink, ReceivedMessage};
pub use tlsrpt_in::TlsRptReport;
