//! Real-world DNS + MTA-STS check without touching port 25.
//!
//! ```sh
//! cargo run -p mail-mta --example mx_lookup -- gmail.com
//! ```

use std::collections::HashMap;
use std::sync::Arc;

use mail_mta::mta_sts::{parse_sts_txt, MtaStsCache};
use mail_mta::tls::{CertPolicy, TlsConfigs};
use mail_mta::tlsrpt::TlsReportCollector;
use mail_mta::MxResolver;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,mail_mta=debug".into()),
        )
        .init();
    let domain = std::env::args().nth(1).unwrap_or_else(|| "gmail.com".to_owned());
    let resolver = Arc::new(MxResolver::new(false, HashMap::new())?);

    println!("== MX for {domain}");
    let mx = match resolver.resolve_mx(&domain).await {
        Ok(mx) => mx,
        Err(mail_mta::DnsError::NullMx) => {
            println!("null MX (RFC 7505): DirectTransport bounces every recipient immediately with 556 5.1.10 \"domain does not accept mail (null MX)\"; no A/AAAA fallback, no retry");
            return Ok(());
        }
        Err(e) => {
            println!("MX resolution failed: {e} (permanent: {})", e.is_permanent());
            return Ok(());
        }
    };
    println!("implicit MX: {}  dnssec-secure: {}", mx.implicit, mx.dnssec_secure);
    for host in &mx.hosts {
        let addrs = match &host.fixed_addrs {
            Some(a) => a.clone(),
            None => resolver.resolve_addrs(&host.host, 25).await.unwrap_or_default(),
        };
        let addrs: Vec<String> = addrs.iter().map(|a| a.ip().to_string()).collect();
        println!("  pref {:>3}  {:<40} {}", host.preference, host.host, addrs.join(", "));
    }

    println!("\n== MTA-STS for {domain}");
    let txt = resolver.txt(&format!("_mta-sts.{domain}")).await.unwrap_or_default();
    println!("_mta-sts TXT: {txt:?}");
    println!("policy id from TXT: {:?}", parse_sts_txt(&txt));
    let tls = TlsConfigs::new()?;
    let sts = MtaStsCache::new(resolver.clone(), tls.for_policy(&CertPolicy::WebPki)?);
    match sts.policy_for(&domain).await {
        Ok(Some(policy)) => {
            println!(
                "fetched https://mta-sts.{domain}/.well-known/mta-sts.txt\n  id={} mode={} max_age={}s\n  mx patterns: {:?}",
                policy.id,
                policy.mode.as_str(),
                policy.max_age.as_secs(),
                policy.mx
            );
            for host in &mx.hosts {
                println!(
                    "  {:<40} {}",
                    host.host,
                    if policy.mx_matches(&host.host) { "matches policy" } else { "NOT in policy" }
                );
            }
        }
        Ok(None) => println!("no MTA-STS policy published"),
        Err(e) => println!("MTA-STS error: {e}"),
    }

    println!("\n== TLS-RPT for {domain}");
    let rpt = resolver.txt(&format!("_smtp._tls.{domain}")).await.unwrap_or_default();
    println!("_smtp._tls TXT: {rpt:?}");
    println!("rua targets: {:?}", TlsReportCollector::parse_rua(&rpt));
    Ok(())
}
