//! Server TLS from PEM files (used both for STARTTLS on 587 and implicit TLS on 465).

use std::io::BufReader;
use std::sync::Arc;

use rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

use crate::config::TlsFiles;
use crate::error::SubmitError;

pub fn acceptor_from_files(files: &TlsFiles) -> Result<TlsAcceptor, SubmitError> {
    let cert_pem = std::fs::read(&files.cert_path)
        .map_err(|e| SubmitError::Tls(format!("read {}: {e}", files.cert_path.display())))?;
    let key_pem = std::fs::read(&files.key_path)
        .map_err(|e| SubmitError::Tls(format!("read {}: {e}", files.key_path.display())))?;
    let certs = rustls_pemfile::certs(&mut BufReader::new(cert_pem.as_slice()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| SubmitError::Tls(format!("certificate pem: {e}")))?;
    if certs.is_empty() {
        return Err(SubmitError::Tls("no certificates in cert file".into()));
    }
    let key = rustls_pemfile::private_key(&mut BufReader::new(key_pem.as_slice()))
        .map_err(|e| SubmitError::Tls(format!("key pem: {e}")))?
        .ok_or_else(|| SubmitError::Tls("no private key in key file".into()))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| SubmitError::Tls(format!("protocol versions: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| SubmitError::Tls(format!("certificate/key mismatch: {e}")))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}
