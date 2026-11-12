//! Signs a message with a throwaway DKIM key and delivers it through
//! `DirectTransport` to a local `mail-inbound` MX via an MX override.
//!
//! First run writes the dev key and a DNS override file for the inbound side
//! (so its DKIM/SPF/DMARC lookups resolve), then exits so you can (re)start
//! `mail-inbound` with `INBOUND_DNS_OVERRIDES_FILE` pointing at it.
//!
//! ```sh
//! cargo run -p mail-mta --example send_local
//! ```
//! Env: `DEV_DIR` (default `/tmp/scribase-mail-dev`), `MTA_MX_OVERRIDE`
//! (default `dev.test=127.0.0.1:2525`), `TO` (default `inbox@dev.test`).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use mail_auth_lib::crypto::{RsaKey, Sha256};
use mail_auth_lib::dkim::generate::DkimKeyPair;
use mail_auth_lib::dkim::DkimSigner;
use mail_auth_lib::headers::HeaderWriter;
use mail_builder::headers::raw::Raw;
use mail_builder::MessageBuilder;
use mail_mta::{DirectTransport, MtaConfig};
use mail_types::{Envelope, Transport};
use rustls_pki_types::{PrivateKeyDer, PrivatePkcs1KeyDer};

const DOMAIN: &str = "dev.test";
const SELECTOR: &str = "s1";

fn write_dev_material(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let pair = DkimKeyPair::generate_rsa(2048)?;
    std::fs::write(dir.join("dkim-rsa.pkcs1.der"), pair.private_key())?;
    let overrides = format!(
        "{SELECTOR}._domainkey.{DOMAIN} TXT v=DKIM1; k=rsa; p={}\n{DOMAIN} TXT v=spf1 ip4:127.0.0.1 ip6:::1 -all\n_dmarc.{DOMAIN} TXT v=DMARC1; p=reject; rua=mailto:dmarc@{DOMAIN}\n",
        pair.encoded_public_key()
    );
    std::fs::write(dir.join("dns-overrides.txt"), overrides)?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,mail_mta=trace".into()),
        )
        .init();
    let dir = PathBuf::from(std::env::var("DEV_DIR").unwrap_or_else(|_| "/tmp/scribase-mail-dev".into()));
    std::fs::create_dir_all(&dir)?;
    let key_path = dir.join("dkim-rsa.pkcs1.der");
    if !key_path.exists() {
        write_dev_material(&dir)?;
        println!(
            "wrote {} and {}\nstart mail-inbound with INBOUND_DNS_OVERRIDES_FILE={} then run this again",
            key_path.display(),
            dir.join("dns-overrides.txt").display(),
            dir.join("dns-overrides.txt").display()
        );
        return Ok(());
    }

    let key_der = std::fs::read(&key_path)?;
    let key = RsaKey::<Sha256>::from_key_der(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(key_der)))?;
    let to = std::env::var("TO").unwrap_or_else(|_| format!("inbox@{DOMAIN}"));
    let mail_id = format!("msg{}", std::process::id());

    let raw = MessageBuilder::new()
        .from(("Scribase Dev", &*format!("noreply@{DOMAIN}")))
        .to(to.as_str())
        .subject("DirectTransport local delivery test")
        .header("X-Mail-Id", Raw::new(mail_id.clone()))
        .header("List-Unsubscribe", Raw::new(format!("<https://{DOMAIN}/u/{mail_id}>")))
        .text_body("Hello from mail-mta.\r\n.leading dot line to exercise dot-stuffing\r\nBye.")
        .html_body("<p>Hello from <b>mail-mta</b>.</p>")
        .write_to_vec()?;
    let signature = DkimSigner::from_key(key)
        .domain(DOMAIN)
        .selector(SELECTOR)
        .headers(["From", "To", "Subject", "Date", "Message-ID", "X-Mail-Id"])
        .sign(&raw)?;
    let mut signed = signature.to_header().into_bytes();
    signed.extend_from_slice(&raw);
    println!("signed message ({} bytes):\n{}", signed.len(), String::from_utf8_lossy(&signed[..signed.len().min(900)]));

    let override_spec = std::env::var("MTA_MX_OVERRIDE").unwrap_or_else(|_| format!("{DOMAIN}=127.0.0.1:2525"));
    let mut overrides: HashMap<String, Vec<SocketAddr>> = HashMap::new();
    for entry in override_spec.split(',') {
        if let Some((d, a)) = entry.split_once('=') {
            overrides.insert(d.trim().to_lowercase(), vec![a.trim().parse()?]);
        }
    }
    let mut cfg = MtaConfig::dev_local(&format!("mta.{DOMAIN}"), overrides);
    // Optional warm-up exercise: DATABASE_URL + MTA_WARMUP=1 + MTA_SOURCE_IP=127.0.0.1
    // (+ MTA_WARMUP_SCHEDULE=1 to hit the cap on the second message).
    cfg.database_url = std::env::var("DATABASE_URL").ok();
    cfg.warmup_enabled = std::env::var("MTA_WARMUP").is_ok_and(|v| v == "1");
    cfg.source_ip = std::env::var("MTA_SOURCE_IP").ok().and_then(|v| v.parse().ok());
    if let Ok(s) = std::env::var("MTA_WARMUP_SCHEDULE") {
        cfg.warmup_schedule = s.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    }
    let transport = DirectTransport::new(cfg).await?;
    if let Some(w) = transport.warmup() {
        println!("warm-up status before send: {:?}", w.status().await?);
    }
    let envelope = Envelope {
        mail_from: format!("bounces+{mail_id}@{DOMAIN}"),
        rcpt_to: vec![to.clone()],
    };
    let results = transport.deliver(&envelope, &signed).await;
    println!("\n== delivery results");
    for r in &results {
        println!(
            "  {:<28} {:?} code={} esc={} host={} msg={}",
            r.rcpt,
            r.outcome,
            r.code,
            r.enhanced.as_deref().unwrap_or("-"),
            r.remote_host.as_deref().unwrap_or("-"),
            r.message
        );
    }
    // A second message on the same transport should reuse the pooled session.
    let results2 = transport.deliver(&envelope, &signed).await;
    println!("second delivery (pooled connection): {:?} code={}", results2[0].outcome, results2[0].code);
    if let Some(report) = transport.tls_reports().take_report(DOMAIN) {
        println!("\n== TLS-RPT aggregate for {DOMAIN}\n{}", serde_json::to_string_pretty(&report)?);
    }
    transport.shutdown();
    Ok(())
}
