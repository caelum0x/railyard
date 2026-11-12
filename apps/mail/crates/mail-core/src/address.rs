//! RFC 5322 mailbox parsing for the shapes the API accepts:
//! `user@example.com` and `Display Name <user@example.com>`.

use crate::error::{CoreError, Result};

/// A parsed mailbox: optional display name plus a validated addr-spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    pub name: Option<String>,
    pub address: String,
}

impl Mailbox {
    /// Parse one mailbox. Rejects control characters, missing `@`, empty
    /// parts and domains without a dot.
    pub fn parse(raw: &str) -> Result<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(CoreError::validation("email address must not be empty"));
        }
        if s.chars().any(|c| c.is_control()) {
            return Err(CoreError::validation(format!(
                "invalid email address `{s}`"
            )));
        }
        let (name, addr) = match (s.rfind('<'), s.ends_with('>')) {
            (Some(open), true) => {
                let name = s[..open].trim().trim_matches('"').trim();
                let addr = &s[open + 1..s.len() - 1];
                ((!name.is_empty()).then(|| name.to_string()), addr.trim())
            }
            _ => (None, s),
        };
        validate_addr_spec(addr)?;
        Ok(Self {
            name,
            address: addr.to_string(),
        })
    }

    /// The domain part, lowercased.
    pub fn domain(&self) -> String {
        self.address
            .rsplit_once('@')
            .map(|(_, d)| d.to_ascii_lowercase())
            .unwrap_or_default()
    }

    /// Render for a header: `"Name" <addr>` or just `addr`.
    pub fn to_header(&self) -> String {
        match &self.name {
            Some(n) if n.chars().all(|c| c.is_ascii() && c != '"' && c != '\\') => {
                format!("\"{n}\" <{}>", self.address)
            }
            Some(n) => format!("{} <{}>", crate::mime::encode_word(n), self.address),
            None => self.address.clone(),
        }
    }
}

fn validate_addr_spec(addr: &str) -> Result<()> {
    let err = || CoreError::validation(format!("invalid email address `{addr}`"));
    let (local, domain) = addr.rsplit_once('@').ok_or_else(err)?;
    if local.is_empty() || local.len() > 64 || domain.is_empty() || addr.len() > 254 {
        return Err(err());
    }
    if local
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>' || c == ',')
    {
        return Err(err());
    }
    validate_domain(domain).map_err(|_| err())
}

/// Validate a bare DNS name (used for domains and the domain part of addresses).
pub fn validate_domain(domain: &str) -> Result<()> {
    let err = || CoreError::validation(format!("invalid domain `{domain}`"));
    if domain.len() > 253
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return Err(err());
    }
    let ok_label = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    if domain.split('.').all(ok_label) {
        Ok(())
    } else {
        Err(err())
    }
}

/// Lowercase an address for suppression-list matching.
pub fn normalize(address: &str) -> String {
    address.trim().to_ascii_lowercase()
}
