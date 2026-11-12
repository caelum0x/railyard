//! TCP listener: admission control, then one `Session` task per connection.
//! Also the shared state the HTTPS ingest reuses.

use std::net::SocketAddr;
use std::sync::Arc;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::config::InboundConfig;
use crate::dns_cache::AuthCaches;
use crate::error::InboundError;
use crate::ingest::{HttpIngest, IngestConfig};
use crate::limits::{Limits, Refusal};
use crate::process::Processor;
use crate::session::{BoxStream, Session};
use crate::sink::InboundSink;
use crate::store::Store;
use crate::tls::acceptor_from_files;
use crate::verify::Verifier;

pub(crate) struct Shared {
    pub cfg: Arc<InboundConfig>,
    pub tls: Option<TlsAcceptor>,
    pub processor: Processor,
    pub limits: Arc<Limits>,
}

impl Shared {
    /// Builds TLS, DNS cache, verifier, storage and the processor. No socket.
    pub(crate) async fn build(cfg: InboundConfig, sink: Arc<dyn InboundSink>) -> Result<Arc<Self>, InboundError> {
        let cfg = Arc::new(cfg);
        let tls = cfg.tls.as_ref().map(acceptor_from_files).transpose()?;
        let caches = Arc::new(AuthCaches::default());
        if let Some(path) = &cfg.dns_overrides_file {
            let n = caches.seed_from_file(path)?;
            tracing::info!(file = %path.display(), records = n, "seeded DNS TXT overrides (dev)");
        }
        let verifier = Verifier::new(&cfg.hostname, caches)?;
        let store = Store::init(&cfg.storage).await?;
        tracing::info!(storage = %store.describe(), "storage ready");
        let processor = Processor::new(cfg.clone(), verifier, store, sink);
        let limits = Arc::new(Limits::new(
            cfg.max_connections,
            cfg.max_connections_per_ip,
            cfg.rate_per_minute,
            cfg.greylist_delay,
        ));
        Ok(Arc::new(Shared { cfg, tls, processor, limits }))
    }
}

pub struct InboundServer {
    shared: Arc<Shared>,
    listener: TcpListener,
}

impl InboundServer {
    /// Builds everything and binds the SMTP listener.
    pub async fn bind(cfg: InboundConfig, sink: Arc<dyn InboundSink>) -> Result<Self, InboundError> {
        let shared = Shared::build(cfg, sink).await?;
        let listener = TcpListener::bind(shared.cfg.listen).await?;
        tracing::info!(
            listen = %listener.local_addr()?,
            hostname = %shared.cfg.hostname,
            domains = ?shared.cfg.domains,
            tls = shared.tls.is_some(),
            greylisting = shared.cfg.greylisting,
            "inbound MX listening"
        );
        Ok(InboundServer { shared, listener })
    }

    /// An HTTPS ingest sharing this server's processor and storage, so a
    /// message arriving over HTTP is handled exactly like one over SMTP.
    pub async fn http_ingest(&self, cfg: IngestConfig) -> Result<HttpIngest, InboundError> {
        HttpIngest::bind_with(self.shared.clone(), cfg).await
    }

    pub fn local_addr(&self) -> Result<SocketAddr, InboundError> {
        Ok(self.listener.local_addr()?)
    }

    /// Accepts connections forever.
    pub async fn run(self) -> Result<(), InboundError> {
        loop {
            let (stream, peer) = match self.listener.accept().await {
                Ok(x) => x,
                Err(e) => {
                    tracing::warn!(error = %e, "accept failed");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
            };
            let shared = self.shared.clone();
            tokio::spawn(async move {
                let mut stream = stream;
                let ticket = match shared.limits.admit(peer.ip()) {
                    Ok(t) => t,
                    Err(why) => {
                        let text = match why {
                            Refusal::TooManyTotal => "421 4.3.2 Too many connections, try again later\r\n",
                            Refusal::TooManyFromIp => "421 4.7.0 Too many connections from your address\r\n",
                            Refusal::RateExceeded => "421 4.7.0 Connection rate limit exceeded\r\n",
                        };
                        tracing::info!(%peer, ?why, "connection refused");
                        let _ = stream.write_all(text.as_bytes()).await;
                        let _ = stream.shutdown().await;
                        return;
                    }
                };
                tracing::debug!(%peer, "connection accepted");
                let session = Session::new(shared, Box::new(stream) as BoxStream, peer);
                if let Err(e) = session.run().await {
                    tracing::debug!(%peer, error = %e, "session ended with error");
                }
                drop(ticket);
            });
        }
    }
}
