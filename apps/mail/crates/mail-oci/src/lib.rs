//! OCI Email Delivery control plane for Scribase Mail.
//!
//! Independent implementation, written without reference to useSend source.
//! Talks to the public OCI REST API (`ctrl.email.<region>.oci.oraclecloud.com`,
//! API version `20170907`) with draft-cavage HTTP signatures (`rsa-sha256`,
//! `Signature version="1"`), implemented here because Oracle ships no Rust
//! SDK. Everything the multi-tenant product needs when a customer verifies a
//! domain: create the OCI email domain, create its DKIM key, approve the
//! sender addresses, optionally register a custom return path, mirror OCI's
//! suppression list, and read the tenancy's service limits.
//!
//! Configuration: `OCI_TENANCY`, `OCI_USER`, `OCI_FINGERPRINT`,
//! `OCI_KEY_FILE`, `OCI_REGION`, `OCI_COMPARTMENT` (default: tenancy), with a
//! fallback to `~/.oci/config` (`OCI_CONFIG_FILE`, profile `OCI_PROFILE`).
//! Private key material is read once and never logged.

pub mod client;
pub mod config;
pub mod dns;
pub mod domains;
pub mod error;
pub mod limits;
pub mod models;
pub mod onboarding;
pub mod senders;
pub mod signer;
pub mod suppressions;

pub use client::OciClient;
pub use config::OciConfig;
pub use dns::{CustomerDnsRecords, DnsRecord};
pub use error::OciError;
pub use limits::SendingLimits;
pub use models::{
    Configuration, Dkim, EmailDomain, EmailReturnPath, LimitValue, Sender, Suppression,
};
pub use onboarding::{onboard_domain, DomainOnboarding};
pub use suppressions::{sync_suppressions, MemoryMirror, SuppressionMirror, SyncReport};
