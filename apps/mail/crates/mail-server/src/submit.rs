//! SMTP submission (ports 587/465) embedded in the API process. Enabled when
//! `SUBMIT_TLS_CERT` is set; every `SUBMIT_*` variable is documented in
//! `mail-submit/src/config.rs`. Sessions authenticate with
//! `mail_core::authenticate_api_key` and queue through `mail_core::enqueue_raw`.

use std::sync::Arc;

use mail_core::{CoreConfig, PgStore};
use mail_submit::{CoreDeps, SubmitConfig};
use mail_types::SenderApprover;

use crate::env;
use crate::oci::Oci;

/// Spawn the listeners. Returns the human-readable bind summary when enabled.
/// `oci`, when `Some` (`OCI_ONBOARDING=on`), is reused as the SMTP
/// submission path's sender approver too — the same relay-rejection gap
/// (SCR-14) exists whether a message comes in over `POST /emails` or SMTP.
pub fn spawn(
    store: PgStore,
    cfg: Arc<CoreConfig>,
    oci: Option<Arc<Oci>>,
) -> anyhow::Result<Option<String>> {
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
    let approver: Option<Arc<dyn SenderApprover>> =
        oci.map(|o| o as Arc<dyn SenderApprover>);
    tokio::spawn(async move {
        if let Err(e) = mail_submit::serve(
            submit_cfg,
            CoreDeps {
                store,
                cfg,
                approver,
            },
        )
        .await
        {
            tracing::error!(error = %e, "SMTP submission stopped");
        }
    });
    Ok(Some(summary))
}
