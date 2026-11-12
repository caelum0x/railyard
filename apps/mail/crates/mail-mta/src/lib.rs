//! Scribase Mail outbound MTA.
//!
//! Independent implementation, written without reference to useSend or
//! Stalwart server source. Implements `mail_types::Transport` by delivering
//! directly to recipient MX hosts: MX/implicit-MX resolution, STARTTLS with
//! rustls, MTA-STS (RFC 8461) and DANE (RFC 7672) enforcement, PIPELINING,
//! SIZE/8BITMIME/SMTPUTF8, per-domain throttling with provider profiles,
//! connection reuse, an IP warm-up scheduler backed by Postgres, and TLS-RPT
//! (RFC 8460) aggregation.
//!
//! Configuration is read from `MTA_*` environment variables; see
//! [`config::MtaConfig::from_env`].

pub mod auth;
pub mod client;
pub mod config;
pub mod relay;
pub mod delivery;
pub mod dns;
pub mod error;
pub mod http;
pub mod mta_sts;
pub mod pool;
pub mod reply;
pub mod send;
pub mod throttle;
pub mod tls;
pub mod tlsrpt;
pub mod transport;
pub mod warmup;

pub use client::{Capabilities, ConnectParams, SmtpConnection};
pub use config::{MtaConfig, ProviderProfile, SmtpTimeouts};
pub use dns::{MxHost, MxResolution, MxResolver, TlsaRecord};
pub use error::{DnsError, MtaError, SmtpError};
pub use mta_sts::{MtaStsCache, StsMode, StsPolicy};
pub use relay::{is_relay_rejection, RelayConfig, RelayHealth, RelayPool, RelayPoolConfig, RelayTls, RELAY_REJECTED_PREFIX};
pub use reply::Reply;
pub use send::dot_stuff;
pub use tlsrpt::{OutgoingTlsReport, TlsReport, TlsReportCollector};
pub use transport::DirectTransport;
pub use warmup::{WarmupDecision, WarmupScheduler, WarmupStatus};
