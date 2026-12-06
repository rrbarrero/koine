//! TLS client configuration shared by MQTT and HTTPS: `rustls` with the
//! `ring` provider (no OpenSSL, static musl builds), the Mozilla roots from
//! `webpki-roots`, plus an optional private CA.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use rustls::{ClientConfig, RootCertStore};

/// Installs `ring` as the process-wide rustls provider. Idempotent.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Client config trusting the public web roots and, if given, every
/// certificate in the PEM file `ca_cert`.
pub fn client_config(ca_cert: Option<&Path>) -> anyhow::Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    if let Some(path) = ca_cert {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path)
            .with_context(|| format!("cannot read CA certificate {}", path.display()))?
            .collect::<Result<_, _>>()
            .with_context(|| format!("invalid PEM in {}", path.display()))?;
        if certs.is_empty() {
            anyhow::bail!("no certificate found in {}", path.display());
        }
        for cert in certs {
            roots
                .add(cert)
                .with_context(|| format!("invalid CA certificate in {}", path.display()))?;
        }
    }
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .context("TLS protocol versions")?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

/// HTTP client using `tls` for HTTPS.
pub fn http_client(tls: &ClientConfig, timeout: Duration) -> anyhow::Result<reqwest::Client> {
    install_crypto_provider();
    reqwest::Client::builder()
        .use_preconfigured_tls(tls.clone())
        .timeout(timeout)
        .build()
        .context("failed to build HTTP client")
}

/// Client for long-lived streams (server-sent events): bounded connect,
/// no overall deadline.
pub fn stream_client(tls: &ClientConfig) -> anyhow::Result<reqwest::Client> {
    install_crypto_provider();
    reqwest::Client::builder()
        .use_preconfigured_tls(tls.clone())
        .connect_timeout(Duration::from_secs(5))
        .build()
        .context("failed to build HTTP client")
}

#[cfg(test)]
pub(crate) mod tests;
