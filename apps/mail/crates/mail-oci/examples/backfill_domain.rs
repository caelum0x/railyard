//! One-off admin backfill: onboard a single customer domain on OCI Email
//! Delivery (email domain + DKIM + approved senders) outside the normal
//! `POST /domains/{id}/verify` flow.
//!
//! Exists for SCR-14 (2026-12-12): a real customer's domain passed our own
//! DNS verification (DKIM/SPF/DMARC) but every send was relay-rejected with
//! `Authorization failed: Body From address <addr> not authorized`, because
//! `OCI_ONBOARDING` was never enabled in production (confirmed via
//! `GET /healthz` -> `"oci_onboarding":false` and the absence of the
//! variable in `/etc/products/scribase-mailrs.env` on the box), so no
//! customer domain had ever been pushed to OCI's control plane. Turning the
//! flag on fixes it for every *future* domain; this backfills the one
//! domain already stuck.
//!
//! ```sh
//! cargo run -p mail-oci --example backfill_domain -- sc.julietzhu.cv hello@sc.julietzhu.cv
//! # extra sender addresses may follow:
//! cargo run -p mail-oci --example backfill_domain -- example.com a@example.com b@example.com
//! ```
//!
//! Uses `~/.oci/config` (or `OCI_*` env vars) exactly like `--example
//! inspect`. Idempotent: safe to re-run for the same domain.

use mail_oci::{onboard_domain, OciClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let domain = args
        .next()
        .ok_or("usage: backfill_domain <domain> <sender@domain> [more senders...]")?;
    let senders: Vec<String> = args.collect();
    if senders.is_empty() {
        return Err("at least one sender address is required".into());
    }
    for s in &senders {
        if !s.to_lowercase().ends_with(&format!("@{}", domain.to_lowercase())) {
            return Err(format!("{s:?} is not an address on {domain:?}").into());
        }
    }

    let client = OciClient::from_env()?;
    let selector = std::env::var("OCI_DKIM_SELECTOR").unwrap_or_else(|_| "scribase-oci".into());
    let dmarc_rua = std::env::var("DMARC_RUA").unwrap_or_else(|_| format!("dmarc@{domain}"));

    println!("onboarding {domain} on OCI ({} senders)...", senders.len());
    let onboarding = onboard_domain(
        &client,
        &domain,
        &selector,
        &senders,
        None, // no custom return path for a one-off backfill
        None, // no own-DKIM TXT line to list alongside OCI's (customer already has one)
        &dmarc_rua,
    )
    .await?;

    println!(
        "email domain: {} state={}",
        onboarding.email_domain.name, onboarding.email_domain.lifecycle_state
    );
    println!(
        "dkim: selector={} state={} record={} -> {}",
        onboarding.dkim.name,
        onboarding.dkim.lifecycle_state,
        onboarding.dkim.dns_subdomain_name.as_deref().unwrap_or("-"),
        onboarding.dkim.cname_record_value.as_deref().unwrap_or("-")
    );
    println!("senders approved: {}", onboarding.senders.len());
    for s in &onboarding.senders {
        println!("  {} state={}", s.email_address, s.lifecycle_state);
    }
    if !onboarding.sender_failures.is_empty() {
        println!("sender failures:");
        for (addr, err) in &onboarding.sender_failures {
            println!("  {addr}: {err}");
        }
    }
    println!("\nDNS the customer must publish for this domain:");
    for r in &onboarding.dns.records {
        println!("  {} {} -> {}", r.purpose, r.name, r.value);
    }
    if !onboarding.dkim_active() {
        println!(
            "\nNOTE: OCI's DKIM key is not ACTIVE yet (state={}). The approved-sender \
             rejection this backfill targets should stop immediately (OCI authorizes the \
             sender independently of DKIM state), but OCI will not *sign* with its own key \
             until the CNAME above is published and OCI verifies it.",
            onboarding.dkim.lifecycle_state
        );
    }
    Ok(())
}
