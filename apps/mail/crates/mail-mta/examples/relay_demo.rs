//! Drives `RelayPool` from `RELAY_*` env against local sinks and prints which
//! relay took each message, so failover and quota behaviour can be watched.
//!
//! ```sh
//! RELAY_PRIMARY_HOST=127.0.0.1 RELAY_PRIMARY_PORT=2601 RELAY_PRIMARY_TLS=none \
//! RELAY_PRIMARY_USER=sink RELAY_PRIMARY_PASS=secret RELAY_PRIMARY_DAILY_QUOTA=3 \
//! RELAY_SECONDARY_HOST=127.0.0.1 RELAY_SECONDARY_PORT=2602 RELAY_SECONDARY_TLS=none \
//! RELAY_SECONDARY_USER=sink RELAY_SECONDARY_PASS=secret RELAY_SECONDARY_NAME=secondary \
//! RELAY_DEMO_COUNT=6 RELAY_DEMO_INTERVAL_MS=1500 cargo run -p mail-mta --example relay_demo
//! ```

use std::sync::Arc;
use std::time::Duration;

use mail_mta::relay::RelayPool;
use mail_types::{Envelope, Transport};

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_owned())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,mail_mta=debug".into()))
        .init();
    let pool = Arc::new(RelayPool::from_env()?);
    let up = pool.probe_all().await;
    println!("probe: {up}/{} relays up", pool.relays().len());
    let _health = pool.spawn_health_checks();

    let count: usize = env_or("RELAY_DEMO_COUNT", "4").parse()?;
    let interval = Duration::from_millis(env_or("RELAY_DEMO_INTERVAL_MS", "1000").parse()?);
    let from = env_or("RELAY_DEMO_FROM", "no-reply@scribase.com");
    let to: Vec<String> = env_or("RELAY_DEMO_TO", "user@example.net").split(',').map(str::to_owned).collect();

    for i in 1..=count {
        let raw = format!(
            "From: <{from}>\r\nTo: <{}>\r\nSubject: relay demo {i}\r\nMessage-ID: <demo-{i}@scribase.com>\r\nDate: Thu, 13 Nov 2026 03:00:00 +0000\r\n\r\nmessage {i}\r\n.leading dot line\r\n",
            to.join(">, <")
        );
        let envelope = Envelope {
            mail_from: env_or("RELAY_DEMO_MAIL_FROM", &format!("bounces+demo{i}@bounce.scribase.com")),
            rcpt_to: to.clone(),
        };
        let results = pool.deliver(&envelope, raw.as_bytes()).await;
        for r in &results {
            println!(
                "msg {i} -> {}: {} {} {:?} via {}",
                r.rcpt,
                r.code,
                r.enhanced.as_deref().unwrap_or("-"),
                r.outcome,
                r.remote_host.as_deref().unwrap_or("-")
            );
            if !r.message.is_empty() && r.code / 100 != 2 {
                println!("        {}", r.message);
            }
        }
        if i < count {
            tokio::time::sleep(interval).await;
        }
    }
    println!("health: {}", serde_json::to_string_pretty(&pool.health())?);
    Ok(())
}
