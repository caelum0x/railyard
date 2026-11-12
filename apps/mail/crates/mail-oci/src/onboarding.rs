//! The one call the product makes when a customer adds a domain: make OCI
//! ready to send for it and return the DNS records to show them.

use crate::client::OciClient;
use crate::dns::CustomerDnsRecords;
use crate::error::OciError;
use crate::models::{Dkim, EmailDomain, EmailReturnPath, Sender};

#[derive(Debug, Clone)]
pub struct DomainOnboarding {
    pub email_domain: EmailDomain,
    pub dkim: Dkim,
    pub return_path: Option<EmailReturnPath>,
    pub senders: Vec<Sender>,
    /// Addresses OCI refused to approve, with the error text.
    pub sender_failures: Vec<(String, String)>,
    pub dns: CustomerDnsRecords,
}

impl DomainOnboarding {
    /// True once OCI reports the DKIM key active (CNAME published and seen).
    pub fn dkim_active(&self) -> bool {
        self.dkim.lifecycle_state == "ACTIVE"
    }

    pub fn all_senders_active(&self) -> bool {
        self.sender_failures.is_empty()
            && self.senders.iter().all(|s| s.lifecycle_state == "ACTIVE")
    }
}

/// Idempotent: safe to call again after the customer adds records or more
/// senders. `return_path_subdomain` (e.g. `bounce`) is optional; `own_dkim`
/// is our `(selector, TXT value)` to list alongside OCI's CNAME.
pub async fn onboard_domain(
    client: &OciClient,
    domain: &str,
    dkim_selector: &str,
    sender_addresses: &[String],
    return_path_subdomain: Option<&str>,
    own_dkim: Option<(&str, &str)>,
    dmarc_rua: &str,
) -> Result<DomainOnboarding, OciError> {
    let email_domain = client.ensure_email_domain(domain).await?;
    // A domain that already signs with an active OCI key keeps it: creating a
    // second selector would make OCI switch keys before the customer has
    // published the new CNAME (the scribase.com case, selector
    // `scribase-fra-20260926`).
    let dkim = match &email_domain.active_dkim_id {
        Some(active) => client.get_dkim(active).await?,
        None => client.create_dkim(&email_domain.id, dkim_selector).await?,
    };
    let return_path = match return_path_subdomain {
        Some(sub) => Some(
            client
                .ensure_email_return_path(&email_domain.id, &format!("{sub}.{}", email_domain.name))
                .await?,
        ),
        None => None,
    };
    let mut senders = Vec::new();
    let mut sender_failures = Vec::new();
    for addr in sender_addresses {
        if !addr
            .to_lowercase()
            .ends_with(&format!("@{}", email_domain.name.to_lowercase()))
        {
            sender_failures.push((addr.clone(), "address is not on this domain".into()));
            continue;
        }
        match client.ensure_approved_sender(addr).await {
            Ok(s) => senders.push(s),
            Err(e) => sender_failures.push((addr.clone(), e.to_string())),
        }
    }
    let dns = CustomerDnsRecords::build(
        &email_domain.name,
        &client.config().region,
        Some(&dkim),
        own_dkim,
        return_path.as_ref(),
        dmarc_rua,
    );
    Ok(DomainOnboarding {
        email_domain,
        dkim,
        return_path,
        senders,
        sender_failures,
        dns,
    })
}
