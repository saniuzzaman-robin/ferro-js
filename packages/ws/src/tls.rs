use std::sync::Arc;

use napi::{Error, Result};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

/// Build the `wss://` acceptor from a PEM certificate chain and a PEM private key.
pub fn build_acceptor(cert_pem: &[u8], key_pem: &[u8]) -> Result<TlsAcceptor> {
    let certs = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| Error::from_reason(format!("Invalid `tls.cert` PEM: {e}")))?;
    if certs.is_empty() {
        return Err(Error::from_reason(
            "Invalid `tls.cert`: no certificate found in the PEM data",
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem)
        .map_err(|e| Error::from_reason(format!("Invalid `tls.key` PEM: {e}")))?;

    // ring rather than aws-lc-rs: aws-lc-rs needs cmake/NASM on every build target. The provider
    // is passed explicitly so no process-wide default has to be installed.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::from_reason(format!("Failed to configure TLS: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| Error::from_reason(format!("Invalid `tls` certificate/key pair: {e}")))?;
    // WebSocket upgrades are HTTP/1.1 only.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}
