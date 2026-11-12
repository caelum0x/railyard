//! Read-only inventory of the OCI Email Delivery tenancy: domains, DKIM,
//! return paths, approved senders, suppressions, submission endpoints and
//! service limits. Makes no create/delete call.
//!
//! ```sh
//! cargo run -p mail-oci --example inspect            # uses ~/.oci/config
//! OCI_COMPARTMENT=ocid1.compartment... cargo run -p mail-oci --example inspect
//! ```

use mail_oci::{sync_suppressions, CustomerDnsRecords, MemoryMirror, OciClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let client = OciClient::from_env()?;
    let cfg = client.config();
    println!(
        "region={} control-plane={} smtp={}",
        cfg.region,
        cfg.email_host(),
        cfg.smtp_host()
    );

    match client.get_email_configuration().await {
        Ok(c) => println!(
            "configuration: smtp_submit={} http_submit={}",
            c.smtp_submit_endpoint, c.http_submit_endpoint
        ),
        Err(e) => println!("configuration: ERROR {e}"),
    }

    let domains = client.list_email_domains().await?;
    println!("\nemail domains: {}", domains.len());
    for d in &domains {
        println!(
            "  {} state={} verification={} spf={:?} active_dkim={}",
            d.name,
            d.lifecycle_state,
            d.domain_verification_status.as_deref().unwrap_or("-"),
            d.is_spf,
            d.active_dkim_id.as_deref().map(|_| "yes").unwrap_or("no")
        );
        match client.list_dkims(&d.id).await {
            Ok(dkims) => {
                for k in dkims {
                    let full = client.get_dkim(&k.id).await.unwrap_or(k);
                    println!(
                        "    dkim selector={} state={} record={} -> {}",
                        full.name,
                        full.lifecycle_state,
                        full.dns_subdomain_name.as_deref().unwrap_or("-"),
                        full.cname_record_value.as_deref().unwrap_or("-")
                    );
                }
            }
            Err(e) => println!("    dkim list ERROR {e}"),
        }
        match client.list_email_return_paths(&d.id).await {
            Ok(rps) => {
                for rp in rps {
                    println!(
                        "    return-path {} state={} cname={}",
                        rp.name,
                        rp.lifecycle_state,
                        rp.cname_record_value.as_deref().unwrap_or("-")
                    );
                }
            }
            Err(e) => println!("    return-path list ERROR {e}"),
        }
    }

    let senders = client.list_senders(None).await?;
    println!("\napproved senders: {}", senders.len());
    for s in &senders {
        println!("  {} state={}", s.email_address, s.lifecycle_state);
    }

    let mirror = MemoryMirror::default();
    match sync_suppressions(&client, &mirror, None).await {
        Ok(r) => {
            println!(
                "\nsuppressions: fetched={} mirrored={} failed={}",
                r.fetched, r.inserted, r.failed
            );
            for s in mirror
                .entries
                .lock()
                .map(|l| l.clone())
                .unwrap_or_default()
                .iter()
                .take(20)
            {
                println!(
                    "  {} reason={} created={}",
                    s.email_address,
                    s.reason.as_deref().unwrap_or("-"),
                    s.time_created.as_deref().unwrap_or("-")
                );
            }
        }
        Err(e) => println!("\nsuppressions: ERROR {e}"),
    }

    match client.get_sending_limits().await {
        Ok(l) => {
            println!("\nemail-delivery limits ({} rows):", l.values.len());
            for v in &l.values {
                let desc = l
                    .definitions
                    .iter()
                    .find(|d| d.name == v.name)
                    .and_then(|d| d.description.clone())
                    .unwrap_or_default();
                println!(
                    "  {} = {} [{}] {}",
                    v.name,
                    v.value.map(|n| n.to_string()).unwrap_or("-".into()),
                    v.scope_type.as_deref().unwrap_or("-"),
                    desc
                );
            }
            println!(
                "picked: daily={:?} per_minute={:?} max_message_size={:?} senders={:?} domains={:?}",
                l.daily_messages, l.per_minute, l.max_message_size, l.approved_senders, l.email_domains
            );
        }
        Err(e) => println!("\nlimits: ERROR {e}"),
    }

    if let Some(d) = domains
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case("scribase.com"))
    {
        let dkim = client
            .list_dkims(&d.id)
            .await?
            .into_iter()
            .find(|k| k.lifecycle_state != "DELETED");
        let dkim = match dkim {
            Some(k) => Some(client.get_dkim(&k.id).await?),
            None => None,
        };
        let records = CustomerDnsRecords::build(
            &d.name,
            &cfg.region,
            dkim.as_ref(),
            None,
            None,
            "dmarc@scribase.com",
        );
        println!("\nDNS records we would show for {}:", d.name);
        for r in records.records {
            println!("  {} {} -> {}", r.kind, r.name, r.value);
        }
    }
    Ok(())
}
