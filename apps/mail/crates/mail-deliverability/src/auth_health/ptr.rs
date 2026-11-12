//! PTR / forward-confirmed reverse DNS for a sending IP.

use std::net::IpAddr;

use super::{AuthResult, Status};
use crate::dns::Dns;

pub async fn check(dns: &Dns, ip: IpAddr) -> AuthResult {
    let subject = ip.to_string();
    let names = match dns.ptr(ip).await {
        Ok(n) => n,
        Err(e) => return AuthResult::new(&subject, "ptr", Status::Fail, format!("PTR lookup failed: {e}")),
    };
    if names.is_empty() {
        return AuthResult::new(
            &subject,
            "ptr",
            Status::Fail,
            "no PTR record (Gmail and Outlook require forward-confirmed reverse DNS)",
        );
    }
    let mut confirmed = Vec::new();
    let mut unconfirmed = Vec::new();
    for name in &names {
        match dns.addrs(name).await {
            Ok(addrs) if addrs.contains(&ip) => confirmed.push(name.clone()),
            Ok(_) => unconfirmed.push(format!("{name} (does not resolve back to {ip})")),
            Err(e) => unconfirmed.push(format!("{name} (forward lookup failed: {e})")),
        }
    }
    if names.len() > 1 {
        unconfirmed.push(format!("{} PTR records; publish exactly one", names.len()));
    }
    match (confirmed.is_empty(), unconfirmed.is_empty()) {
        (false, true) => AuthResult::new(&subject, "ptr", Status::Ok, format!("FCrDNS ok: {}", confirmed.join(", "))),
        (false, false) => AuthResult::new(
            &subject,
            "ptr",
            Status::Warn,
            format!("{} confirmed; {}", confirmed.join(", "), unconfirmed.join("; ")),
        ),
        (true, _) => AuthResult::new(&subject, "ptr", Status::Fail, unconfirmed.join("; ")),
    }
}
