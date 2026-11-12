//! Email domains, DKIM keys and custom return paths.

use crate::client::{with_query, OciClient};
use crate::error::OciError;
use crate::models::{
    CreateDkimDetails, CreateEmailDomainDetails, CreateEmailReturnPathDetails, Dkim, EmailDomain,
    EmailReturnPath,
};

const BASE: &str = "/20170907";

fn normalise(domain: &str) -> String {
    domain.trim().trim_end_matches('.').to_lowercase()
}

/// Deterministic `opc-retry-token` so a retried create cannot double-create.
fn retry_token(parts: &[&str]) -> String {
    let joined = parts.join("|");
    let digest = <sha2::Sha256 as sha2::Digest>::digest(joined.as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

impl OciClient {
    pub async fn list_email_domains(&self) -> Result<Vec<EmailDomain>, OciError> {
        let pq = with_query(
            &format!("{BASE}/emailDomains"),
            &[
                ("compartmentId", Some(self.config().compartment.as_str())),
                ("limit", Some("100")),
            ],
        );
        self.get_all(&self.email_host(), &pq).await
    }

    pub async fn get_email_domain(&self, id: &str) -> Result<EmailDomain, OciError> {
        self.get_json(&self.email_host(), &format!("{BASE}/emailDomains/{id}"))
            .await
    }

    /// Finds the email domain by DNS name (exact, case-insensitive), skipping
    /// deleted ones.
    pub async fn find_email_domain(&self, domain: &str) -> Result<Option<EmailDomain>, OciError> {
        let want = normalise(domain);
        let pq = with_query(
            &format!("{BASE}/emailDomains"),
            &[
                ("compartmentId", Some(self.config().compartment.as_str())),
                ("name", Some(want.as_str())),
            ],
        );
        let found: Vec<EmailDomain> = self.get_all(&self.email_host(), &pq).await?;
        Ok(found.into_iter().find(|d| {
            normalise(&d.name) == want
                && d.lifecycle_state != "DELETED"
                && d.lifecycle_state != "DELETING"
        }))
    }

    pub async fn create_email_domain(
        &self,
        domain: &str,
        description: Option<&str>,
    ) -> Result<EmailDomain, OciError> {
        let name = normalise(domain);
        let body = CreateEmailDomainDetails {
            name: &name,
            compartment_id: &self.config().compartment,
            description,
        };
        let token = retry_token(&["email-domain", &name, &self.config().compartment]);
        self.post_json(
            &self.email_host(),
            &format!("{BASE}/emailDomains"),
            &body,
            Some(&token),
        )
        .await
    }

    /// Returns the existing email domain or creates it. Never duplicates.
    pub async fn ensure_email_domain(&self, domain: &str) -> Result<EmailDomain, OciError> {
        if let Some(existing) = self.find_email_domain(domain).await? {
            tracing::info!(domain, id = %existing.id, state = %existing.lifecycle_state, "oci email domain exists");
            return Ok(existing);
        }
        let created = self
            .create_email_domain(domain, Some("managed by Scribase Mail"))
            .await?;
        tracing::info!(domain, id = %created.id, state = %created.lifecycle_state, "oci email domain created");
        Ok(created)
    }

    pub async fn delete_email_domain(&self, id: &str) -> Result<(), OciError> {
        self.delete(&self.email_host(), &format!("{BASE}/emailDomains/{id}"))
            .await
    }

    pub async fn list_dkims(&self, email_domain_id: &str) -> Result<Vec<Dkim>, OciError> {
        let pq = with_query(
            &format!("{BASE}/dkims"),
            &[
                ("emailDomainId", Some(email_domain_id)),
                ("limit", Some("100")),
            ],
        );
        self.get_all(&self.email_host(), &pq).await
    }

    pub async fn get_dkim(&self, id: &str) -> Result<Dkim, OciError> {
        self.get_json(&self.email_host(), &format!("{BASE}/dkims/{id}"))
            .await
    }

    /// Creates (or returns the existing) DKIM key for `selector` on the
    /// domain. The returned record's `dns_subdomain_name` → `cname_record_value`
    /// is the CNAME the customer must publish.
    pub async fn create_dkim(
        &self,
        email_domain_id: &str,
        selector: &str,
    ) -> Result<Dkim, OciError> {
        let existing = self.list_dkims(email_domain_id).await?;
        if let Some(d) = existing.into_iter().find(|d| {
            d.name == selector
                && !matches!(
                    d.lifecycle_state.as_str(),
                    "DELETED" | "DELETING" | "FAILED"
                )
        }) {
            tracing::info!(selector, id = %d.id, state = %d.lifecycle_state, "oci dkim exists");
            // List summaries may omit the record values; fetch the full object.
            return self.get_dkim(&d.id).await;
        }
        let body = CreateDkimDetails {
            email_domain_id,
            name: selector,
            description: Some("managed by Scribase Mail"),
        };
        let token = retry_token(&["dkim", email_domain_id, selector]);
        let created: Dkim = self
            .post_json(
                &self.email_host(),
                &format!("{BASE}/dkims"),
                &body,
                Some(&token),
            )
            .await?;
        tracing::info!(selector, id = %created.id, state = %created.lifecycle_state, "oci dkim created");
        Ok(created)
    }

    pub async fn delete_dkim(&self, id: &str) -> Result<(), OciError> {
        self.delete(&self.email_host(), &format!("{BASE}/dkims/{id}"))
            .await
    }

    pub async fn list_email_return_paths(
        &self,
        email_domain_id: &str,
    ) -> Result<Vec<EmailReturnPath>, OciError> {
        let pq = with_query(
            &format!("{BASE}/emailReturnPaths"),
            &[
                ("parentResourceId", Some(email_domain_id)),
                ("limit", Some("100")),
            ],
        );
        self.get_all(&self.email_host(), &pq).await
    }

    pub async fn get_email_return_path(&self, id: &str) -> Result<EmailReturnPath, OciError> {
        self.get_json(&self.email_host(), &format!("{BASE}/emailReturnPaths/{id}"))
            .await
    }

    /// Custom return path (`name` is a subdomain of the email domain, e.g.
    /// `bounce.example.com`) so the envelope sender aligns with the From
    /// domain for SPF/DMARC. The customer publishes the returned CNAME.
    pub async fn ensure_email_return_path(
        &self,
        email_domain_id: &str,
        name: &str,
    ) -> Result<EmailReturnPath, OciError> {
        let want = normalise(name);
        let existing = self.list_email_return_paths(email_domain_id).await?;
        if let Some(rp) = existing.into_iter().find(|r| {
            normalise(&r.name) == want
                && !matches!(
                    r.lifecycle_state.as_str(),
                    "DELETED" | "DELETING" | "FAILED"
                )
        }) {
            return self.get_email_return_path(&rp.id).await;
        }
        let body = CreateEmailReturnPathDetails {
            parent_resource_id: email_domain_id,
            name: &want,
            description: Some("managed by Scribase Mail"),
        };
        let token = retry_token(&["return-path", email_domain_id, &want]);
        self.post_json(
            &self.email_host(),
            &format!("{BASE}/emailReturnPaths"),
            &body,
            Some(&token),
        )
        .await
    }
}
