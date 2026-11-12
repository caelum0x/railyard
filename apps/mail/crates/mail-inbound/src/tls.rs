//! Server TLS configuration from PEM files (STARTTLS, RFC 3207).

use std::io::BufReader;
use std::sync::Arc;

use rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

use crate::config::TlsFiles;
use crate::error::InboundError;

/// Builds a `TlsAcceptor` from a certificate chain and private key in PEM form.
pub fn acceptor_from_files(files: &TlsFiles) -> Result<TlsAcceptor, InboundError> {
    let cert_pem = std::fs::read(&files.cert_path).map_err(|e| {
        InboundError::Tls(format!("read {}: {e}", files.cert_path.display()))
    })?;
    let key_pem = std::fs::read(&files.key_path)
        .map_err(|e| InboundError::Tls(format!("read {}: {e}", files.key_path.display())))?;
    let certs = rustls_pemfile::certs(&mut BufReader::new(cert_pem.as_slice()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| InboundError::Tls(format!("certificate pem: {e}")))?;
    if certs.is_empty() {
        return Err(InboundError::Tls("no certificates in cert file".into()));
    }
    let key = rustls_pemfile::private_key(&mut BufReader::new(key_pem.as_slice()))
        .map_err(|e| InboundError::Tls(format!("key pem: {e}")))?
        .ok_or_else(|| InboundError::Tls("no private key in key file".into()))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| InboundError::Tls(format!("protocol versions: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| InboundError::Tls(format!("certificate/key mismatch: {e}")))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}
