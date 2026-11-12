//! rustls client configurations: WebPKI (MTA-STS), DANE (TLSA), and
//! encryption-only (opportunistic / dev).

use std::fmt;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256, Sha512};
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::dns::TlsaRecord;
use crate::error::MtaError;
use hickory_resolver::proto::rr::rdata::tlsa::{CertUsage, Matching, Selector};

/// How the server certificate is checked for one connection.
#[derive(Debug, Clone)]
pub enum CertPolicy {
    /// Encrypt only; any certificate is accepted (opportunistic TLS, RFC 7435).
    EncryptOnly,
    /// Full WebPKI validation against the given name (MTA-STS enforce).
    WebPki,
    /// DANE: the presented chain must match one of the TLSA records.
    Dane(Vec<TlsaRecord>),
}

/// Pre-built client configs shared by all connections.
pub struct TlsConfigs {
    provider: Arc<CryptoProvider>,
    webpki: Arc<WebPkiServerVerifier>,
    encrypt_only: Arc<ClientConfig>,
    webpki_cfg: Arc<ClientConfig>,
}

impl TlsConfigs {
    pub fn new() -> Result<Self, MtaError> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        for err in &native.errors {
            tracing::warn!(error = %err, "skipping unreadable native root certificate");
        }
        let (added, _ignored) = roots.add_parsable_certificates(native.certs);
        if added == 0 {
            return Err(MtaError::Tls("no native root certificates found".into()));
        }
        let webpki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|e| MtaError::Tls(format!("webpki verifier: {e}")))?;
        let webpki_cfg = Arc::new(Self::config_with(provider.clone(), webpki.clone())?);
        let encrypt_only = Arc::new(Self::config_with(
            provider.clone(),
            Arc::new(EncryptOnlyVerifier {
                inner: webpki.clone(),
            }),
        )?);
        Ok(TlsConfigs {
            provider,
            webpki,
            encrypt_only,
            webpki_cfg,
        })
    }

    fn config_with(
        provider: Arc<CryptoProvider>,
        verifier: Arc<dyn ServerCertVerifier>,
    ) -> Result<ClientConfig, MtaError> {
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| MtaError::Tls(format!("protocol versions: {e}")))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        Ok(cfg)
    }

    /// Config for one connection under `policy`.
    pub fn for_policy(&self, policy: &CertPolicy) -> Result<Arc<ClientConfig>, MtaError> {
        match policy {
            CertPolicy::EncryptOnly => Ok(self.encrypt_only.clone()),
            CertPolicy::WebPki => Ok(self.webpki_cfg.clone()),
            CertPolicy::Dane(records) => Ok(Arc::new(Self::config_with(
                self.provider.clone(),
                Arc::new(DaneVerifier {
                    inner: self.webpki.clone(),
                    records: records.clone(),
                }),
            )?)),
        }
    }
}

/// Accepts any certificate but still verifies handshake signatures.
struct EncryptOnlyVerifier {
    inner: Arc<WebPkiServerVerifier>,
}

impl fmt::Debug for EncryptOnlyVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EncryptOnlyVerifier")
    }
}

impl ServerCertVerifier for EncryptOnlyVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// DANE verifier (RFC 7672). Usages 2/3 need no PKIX; 0/1 also run WebPKI.
struct DaneVerifier {
    inner: Arc<WebPkiServerVerifier>,
    records: Vec<TlsaRecord>,
}

impl fmt::Debug for DaneVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DaneVerifier({} records)", self.records.len())
    }
}

fn selected_bytes(cert: &CertificateDer<'_>, selector: Selector) -> Option<Vec<u8>> {
    match selector {
        Selector::Full => Some(cert.as_ref().to_vec()),
        Selector::Spki => X509Certificate::from_der(cert.as_ref())
            .ok()
            .map(|(_, parsed)| parsed.public_key().raw.to_vec()),
        _ => None,
    }
}

fn tlsa_matches(record: &TlsaRecord, cert: &CertificateDer<'_>) -> bool {
    let Some(bytes) = selected_bytes(cert, record.selector) else {
        return false;
    };
    match record.matching {
        Matching::Raw => bytes == record.data,
        Matching::Sha256 => Sha256::digest(&bytes).as_slice() == record.data.as_slice(),
        Matching::Sha512 => Sha512::digest(&bytes).as_slice() == record.data.as_slice(),
        _ => false,
    }
}

impl ServerCertVerifier for DaneVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let mut pkix_checked = None;
        for record in &self.records {
            let matched = match record.usage {
                CertUsage::DaneEe => tlsa_matches(record, end_entity),
                CertUsage::DaneTa => intermediates.iter().any(|c| tlsa_matches(record, c)),
                CertUsage::PkixEe | CertUsage::PkixTa => {
                    let pkix_ok = *pkix_checked.get_or_insert_with(|| {
                        self.inner
                            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
                            .is_ok()
                    });
                    pkix_ok
                        && if record.usage == CertUsage::PkixEe {
                            tlsa_matches(record, end_entity)
                        } else {
                            intermediates.iter().any(|c| tlsa_matches(record, c))
                        }
                }
                _ => false,
            };
            if matched {
                return Ok(ServerCertVerified::assertion());
            }
        }
        Err(rustls::Error::General(
            "no TLSA record matched the presented certificate chain (DANE failure)".into(),
        ))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}
