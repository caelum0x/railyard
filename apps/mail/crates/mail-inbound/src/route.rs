//! Recipient classification: what an accepted RCPT TO means for us.

use crate::config::InboundConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// `bounces+<id>@domain`: a DSN (or ARF) about the message with this id.
    Bounce { id: String },
    /// `dmarc@domain`: DMARC aggregate reports.
    DmarcReports,
    /// `tls-rpt@domain`: SMTP TLS reports.
    TlsReports,
    /// `postmaster@` / `abuse@`: always accepted (RFC 5321 §4.5.1), stored like a mailbox.
    RoleAccount { local: String },
    /// Any other mailbox on an inbound-enabled domain.
    Mailbox { local: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RcptReject {
    /// 501 5.1.3: not `local@domain`.
    BadSyntax,
    /// 550 5.7.1: the domain is not one of ours.
    RelayDenied,
    /// 550 5.1.1: our domain, but nothing listens at that local part.
    UnknownUser,
}

impl RcptReject {
    pub fn reply(&self) -> &'static str {
        match self {
            RcptReject::BadSyntax => "501 5.1.3 Bad recipient address syntax\r\n",
            RcptReject::RelayDenied => "550 5.7.1 Relaying denied; this server accepts mail only for its own domains\r\n",
            RcptReject::UnknownUser => "550 5.1.1 The email account that you tried to reach does not exist\r\n",
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'='))
}

/// Splits `local@domain`, lower-casing the domain only.
pub fn split_address(addr: &str) -> Option<(&str, String)> {
    let (local, domain) = addr.rsplit_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains(['@', ' ', '<', '>']) {
        return None;
    }
    Some((local, domain.trim_end_matches('.').to_lowercase()))
}

/// Decides whether and how to accept a recipient. Never accepts foreign domains.
pub fn classify(cfg: &InboundConfig, addr: &str) -> Result<(Route, String), RcptReject> {
    let (local, domain) = split_address(addr).ok_or(RcptReject::BadSyntax)?;
    if !cfg.accepts_domain(&domain) {
        return Err(RcptReject::RelayDenied);
    }
    let local_lc = local.to_lowercase();
    let prefix = format!("{}+", cfg.bounce_local_prefix.to_lowercase());
    if local_lc.starts_with(&prefix) {
        // Preserve the id's original case; ids may be case-sensitive tokens.
        let id = &local[prefix.len()..];
        if !valid_id(id) {
            return Err(RcptReject::UnknownUser);
        }
        return Ok((Route::Bounce { id: id.to_owned() }, domain));
    }
    if local_lc == cfg.dmarc_local.to_lowercase() {
        return Ok((Route::DmarcReports, domain));
    }
    if local_lc == cfg.tlsrpt_local.to_lowercase() {
        return Ok((Route::TlsReports, domain));
    }
    if local_lc == "postmaster" || local_lc == "abuse" {
        return Ok((Route::RoleAccount { local: local_lc }, domain));
    }
    if cfg.receives_mail_for(&domain) {
        return Ok((Route::Mailbox { local: local.to_owned() }, domain));
    }
    Err(RcptReject::UnknownUser)
}
