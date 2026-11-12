//! Approved senders and the tenancy's submission configuration.
//!
//! What is true about OCI approved senders (checked against the public API
//! schema, `CreateSenderDetails { compartmentId, emailAddress }`): a sender
//! is one exact e-mail address. There is no wildcard or domain-wide sender in
//! the API; the "domain" query parameter on ListSenders only filters. So for
//! every From address a customer wants to use we create one Sender. OCI
//! links each sender to its EmailDomain (`emailDomainId`) when the domain
//! exists, which is what makes DKIM signing with the domain's key apply.

use crate::client::{with_query, OciClient};
use crate::error::OciError;
use crate::models::{Configuration, CreateSenderDetails, Sender};

const BASE: &str = "/20170907";

fn normalise(address: &str) -> String {
    address.trim().to_lowercase()
}

impl OciClient {
    /// All senders in the compartment, optionally filtered by domain.
    pub async fn list_senders(&self, domain: Option<&str>) -> Result<Vec<Sender>, OciError> {
        let domain = domain.map(normalise);
        let pq = with_query(
            &format!("{BASE}/senders"),
            &[
                ("compartmentId", Some(self.config().compartment.as_str())),
                ("domain", domain.as_deref()),
                ("limit", Some("500")),
            ],
        );
        self.get_all(&self.email_host(), &pq).await
    }

    pub async fn get_sender(&self, id: &str) -> Result<Sender, OciError> {
        self.get_json(&self.email_host(), &format!("{BASE}/senders/{id}"))
            .await
    }

    pub async fn find_sender(&self, address: &str) -> Result<Option<Sender>, OciError> {
        let want = normalise(address);
        let pq = with_query(
            &format!("{BASE}/senders"),
            &[
                ("compartmentId", Some(self.config().compartment.as_str())),
                ("emailAddress", Some(want.as_str())),
            ],
        );
        let found: Vec<Sender> = self.get_all(&self.email_host(), &pq).await?;
        Ok(found.into_iter().find(|s| {
            normalise(&s.email_address) == want
                && !matches!(s.lifecycle_state.as_str(), "DELETED" | "DELETING")
        }))
    }

    pub async fn create_sender(&self, address: &str) -> Result<Sender, OciError> {
        let addr = normalise(address);
        if !addr.contains('@') || addr.starts_with('@') || addr.ends_with('@') {
            return Err(OciError::Config(format!(
                "{address:?} is not an e-mail address"
            )));
        }
        let body = CreateSenderDetails {
            compartment_id: &self.config().compartment,
            email_address: &addr,
        };
        let digest = <sha2::Sha256 as sha2::Digest>::digest(
            format!("sender|{addr}|{}", self.config().compartment).as_bytes(),
        );
        let token: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
        self.post_json(
            &self.email_host(),
            &format!("{BASE}/senders"),
            &body,
            Some(&token),
        )
        .await
    }

    /// Returns the existing approved sender or creates it. A 409 from a
    /// concurrent create is resolved by re-reading.
    pub async fn ensure_approved_sender(&self, address: &str) -> Result<Sender, OciError> {
        if let Some(s) = self.find_sender(address).await? {
            tracing::info!(address, id = %s.id, state = %s.lifecycle_state, "oci approved sender exists");
            return Ok(s);
        }
        match self.create_sender(address).await {
            Ok(s) => {
                tracing::info!(address, id = %s.id, state = %s.lifecycle_state, "oci approved sender created");
                Ok(s)
            }
            Err(e) if e.is_conflict() => self.find_sender(address).await?.ok_or(e),
            Err(e) => Err(e),
        }
    }

    pub async fn delete_sender(&self, id: &str) -> Result<(), OciError> {
        self.delete(&self.email_host(), &format!("{BASE}/senders/{id}"))
            .await
    }

    /// Tenancy-wide SMTP and HTTP submission endpoints for this region.
    pub async fn get_email_configuration(&self) -> Result<Configuration, OciError> {
        let pq = with_query(
            &format!("{BASE}/configuration"),
            &[("compartmentId", Some(self.config().tenancy.as_str()))],
        );
        self.get_json(&self.email_host(), &pq).await
    }
}
