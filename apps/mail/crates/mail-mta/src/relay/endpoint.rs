//! One configured relay: connect (implicit TLS / STARTTLS / plain), AUTH,
//! probe, and a single delivery attempt.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use mail_types::Envelope;

use crate::client::{ConnectParams, SmtpConnection};
use crate::error::SmtpError;
use crate::relay::classify::RelayFailure;
use crate::relay::config::{RelayConfig, RelayTls};
use crate::relay::state::{RelayHealth, RelayState};
use crate::relay::transaction::{relay_transaction, RelayAttempt};
use crate::tls::{CertPolicy, TlsConfigs};

pub struct Relay {
    pub cfg: RelayConfig,
    pub state: RelayState,
    params: ConnectParams,
    tls: Arc<TlsConfigs>,
    cert_policy: CertPolicy,
}

impl Relay {
    pub fn new(cfg: RelayConfig, params: ConnectParams, tls: Arc<TlsConfigs>, trust_any: bool) -> Self {
        Relay {
            cfg,
            state: RelayState::default(),
            params,
            tls,
            cert_policy: if trust_any { CertPolicy::EncryptOnly } else { CertPolicy::WebPki },
        }
    }

    pub fn name(&self) -> &str {
        &self.cfg.name
    }

    pub fn health(&self) -> RelayHealth {
        self.state.snapshot(&self.cfg.name, self.cfg.daily_quota)
    }

    async fn addresses(&self) -> Result<Vec<SocketAddr>, SmtpError> {
        let target = format!("{}:{}", self.cfg.host, self.cfg.port);
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host(&target)
            .await
            .map_err(|e| SmtpError::io("resolve relay", e))?
            .collect();
        if addrs.is_empty() {
            return Err(SmtpError::Protocol(format!("{} resolves to no addresses", self.cfg.host)));
        }
        Ok(addrs)
    }

    async fn connect_one(&self, addr: SocketAddr) -> Result<SmtpConnection, SmtpError> {
        let host = &self.cfg.host;
        let tls_cfg = self.tls.for_policy(&self.cert_policy).map_err(|e| SmtpError::Tls(e.to_string()))?;
        let mut conn = match self.cfg.tls {
            RelayTls::Implicit => SmtpConnection::connect_implicit_tls(addr, host, &self.params, tls_cfg).await?,
            RelayTls::StartTls => {
                let mut c = SmtpConnection::connect(addr, host, &self.params).await?;
                c.starttls(tls_cfg, host).await?;
                c
            }
            RelayTls::None => SmtpConnection::connect(addr, host, &self.params).await?,
        };
        if let (Some(user), Some(pass)) = (&self.cfg.username, &self.cfg.password) {
            let cleartext_ok = self.cfg.tls == RelayTls::None;
            if let Err(e) = conn.authenticate(user, pass, cleartext_ok).await {
                conn.quit().await;
                return Err(e);
            }
        }
        Ok(conn)
    }

    /// Fresh authenticated session, trying every resolved address.
    pub async fn open(&self) -> Result<SmtpConnection, SmtpError> {
        let mut last = SmtpError::Protocol("no addresses tried".into());
        for addr in self.addresses().await? {
            match self.connect_one(addr).await {
                Ok(c) => return Ok(c),
                Err(e) => {
                    tracing::warn!(relay = %self.cfg.name, %addr, error = %e, "relay connection failed");
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// Health probe: connect + AUTH + QUIT. Updates state.
    pub async fn probe(&self, backoff: Duration, max_backoff: Duration) -> bool {
        match self.open().await {
            Ok(conn) => {
                conn.quit().await;
                let was_down = self.state.is_unhealthy();
                self.state.mark_success();
                if was_down {
                    tracing::info!(relay = %self.cfg.name, "relay recovered");
                }
                true
            }
            Err(e) => {
                let wait = self.state.mark_failure(e.to_string(), backoff, max_backoff);
                tracing::warn!(relay = %self.cfg.name, error = %e, backoff_secs = wait.as_secs(), "relay probe failed");
                false
            }
        }
    }

    /// One delivery attempt. Quota reservation is the caller's job.
    pub async fn attempt(&self, envelope: &Envelope, raw: &[u8]) -> RelayAttempt {
        if let Some(max) = self.cfg.max_message_size {
            if raw.len() > max {
                let reply = crate::reply::Reply::synthetic(552, Some("5.3.4"), format!("message of {} bytes exceeds relay limit {max}", raw.len()));
                return RelayAttempt::Rejected(crate::relay::classify::rejected_results(
                    &envelope.rcpt_to,
                    &self.cfg.name,
                    "pre-flight",
                    &reply,
                    crate::relay::classify::RejectKind::TooLarge,
                ));
            }
        }
        let mut conn = match self.open().await {
            Ok(c) => c,
            Err(e) => return RelayAttempt::Failed(RelayFailure::Connection(format!("{}: {e}", self.cfg.name))),
        };
        let outcome = relay_transaction(&mut conn, &self.cfg.name, envelope, raw).await;
        conn.quit().await;
        outcome
    }
}
