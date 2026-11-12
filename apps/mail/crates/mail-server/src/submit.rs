//! SMTP submission (ports 587/465) embedded in the API process. Enabled when
//! `SUBMIT_TLS_CERT` is set; every `SUBMIT_*` variable is documented in
//! `mail-submit/src/config.rs`. Sessions authenticate with
//! `mail_core::authenticate_api_key` and queue through `mail_core::enqueue_raw`.

use std::sync::Arc;

use mail_core::{CoreConfig, PgStore};
use mail_submit::{CoreDeps, SubmitConfig};

use crate::env;

/// Spawn the listeners. Returns the human-readable bind summary when enabled.
pub fn spawn(store: PgStore, cfg: Arc<CoreConfig>) -> anyhow::Result<Option<String>> {
    if env::opt("SUBMIT_TLS_CERT").is_none() {
        tracing::info!("SMTP submission disabled (SUBMIT_TLS_CERT unset)");
        return Ok(None);
    }
    let submit_cfg = SubmitConfig::from_env().map_err(|e| anyhow::anyhow!("submission config: {e}"))?;
    let summary = format!(
        "starttls={} implicit_tls={}",
        submit_cfg
            .starttls_addr
            .map(|a| a.to_string())
            .unwrap_or_else(|| "off".into()),
        submit_cfg
            .implicit_tls_addr
            .map(|a| a.to_string())
            .unwrap_or_else(|| "off".into())
    );
    tokio::spawn(async move {
        if let Err(e) = mail_submit::serve(submit_cfg, CoreDeps { store, cfg }).await {
            tracing::error!(error = %e, "SMTP submission stopped");
        }
    });
    Ok(Some(summary))
}
