//! TLS tests against ephemeral servers with `rcgen` certificates, plus the
//! PKI helpers the MQTT and HTTP tests reuse.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::{client_config, http_client, install_crypto_provider};

/// A private CA and a server certificate for `localhost` it signed.
pub(crate) struct Pki {
    /// PEM file of the CA, for `--ca-cert`.
    pub ca_file: PathBuf,
    /// Server config presenting the `localhost` certificate.
    pub server: Arc<ServerConfig>,
    _dir: tempfile::TempDir,
}

fn server_config(cert: CertificateDer<'static>, key: &KeyPair) -> Arc<ServerConfig> {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let mut config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

impl Pki {
    /// CA plus a `localhost` leaf certificate signed by it.
    pub(crate) fn new() -> Self {
        install_crypto_provider();
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let issuer = Issuer::from_params(&ca_params, &ca_key);
        let leaf_key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .signed_by(&leaf_key, &issuer)
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let ca_file = dir.path().join("ca.pem");
        std::fs::write(&ca_file, ca_cert.pem()).unwrap();
        Self {
            ca_file,
            server: server_config(leaf.der().clone(), &leaf_key),
            _dir: dir,
        }
    }

    /// Server config with a self-signed `localhost` certificate no client
    /// trusts.
    pub(crate) fn self_signed_server() -> Arc<ServerConfig> {
        install_crypto_provider();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        server_config(cert.der().clone(), &key)
    }
}

/// TLS server that answers every connection with `HTTP/1.1 200` after the
/// handshake.
pub(crate) async fn https_ok_server(config: Arc<ServerConfig>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(config);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(tcp).await {
                    let mut buf = [0u8; 4096];
                    let _ = tls.read(&mut buf).await;
                    let _ = tls
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                        )
                        .await;
                    let _ = tls.shutdown().await;
                }
            });
        }
    });
    addr
}

/// TLS terminator in front of a plain TCP service at `backend`.
pub(crate) async fn tls_proxy(config: Arc<ServerConfig>, backend: SocketAddr) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(config);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let Ok(mut upstream) = TcpStream::connect(backend).await else {
                    return;
                };
                let _ = tokio::io::copy_bidirectional(&mut tls, &mut upstream).await;
            });
        }
    });
    addr
}

async fn handshake(
    server: Arc<ServerConfig>,
    ca: Option<&std::path::Path>,
    name: &str,
) -> std::io::Result<()> {
    let addr = https_ok_server(server).await;
    let connector = TlsConnector::from(client_config(ca).unwrap());
    let tcp = TcpStream::connect(addr).await?;
    let name = ServerName::try_from(name.to_owned()).unwrap();
    connector.connect(name, tcp).await.map(|_| ())
}

#[tokio::test]
async fn trusts_a_server_signed_by_the_given_ca() {
    let pki = Pki::new();
    handshake(pki.server.clone(), Some(&pki.ca_file), "localhost")
        .await
        .unwrap();
}

#[tokio::test]
async fn rejects_an_untrusted_ca() {
    let pki = Pki::new();
    // Signed by our CA, but the client was not told to trust it.
    assert!(
        handshake(pki.server.clone(), None, "localhost")
            .await
            .is_err()
    );
    // Self-signed, even with an unrelated CA configured.
    assert!(
        handshake(Pki::self_signed_server(), Some(&pki.ca_file), "localhost")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn rejects_a_wrong_hostname() {
    let pki = Pki::new();
    let err = handshake(pki.server.clone(), Some(&pki.ca_file), "other.example")
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .to_lowercase()
            .contains("not valid for name"),
        "{err}"
    );
}

#[test]
fn rejects_a_missing_or_empty_ca_file() {
    let dir = tempfile::tempdir().unwrap();
    assert!(client_config(Some(&dir.path().join("missing.pem"))).is_err());
    let empty = dir.path().join("empty.pem");
    std::fs::write(&empty, "").unwrap();
    assert!(client_config(Some(&empty)).is_err());
}

#[tokio::test]
async fn https_client_follows_the_same_rules() {
    let pki = Pki::new();
    let addr = https_ok_server(pki.server.clone()).await;
    let url = format!("https://localhost:{}/", addr.port());
    let get = |ca: Option<PathBuf>, url: String| async move {
        let tls = client_config(ca.as_deref()).unwrap();
        let http = http_client(&tls, Duration::from_secs(5)).unwrap();
        http.get(url).send().await
    };
    let ok = get(Some(pki.ca_file.clone()), url.clone()).await.unwrap();
    assert_eq!(ok.status(), 200);
    assert!(get(None, url).await.is_err(), "untrusted CA must fail");
    // 127.0.0.1 is not in the certificate's names.
    let by_ip = format!("https://127.0.0.1:{}/", addr.port());
    assert!(
        get(Some(pki.ca_file.clone()), by_ip).await.is_err(),
        "wrong host must fail"
    );
}
