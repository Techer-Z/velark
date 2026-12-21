use quinn::rustls::{
    self,
    pki_types::{CertificateDer, PrivateKeyDer},
};
pub type Error = Box<dyn std::error::Error + Send + Sync>;
/// Local certificate chain in leaf-first order and matching private key.
pub struct Identity {
    pub chain: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
}
pub fn trust(roots: Vec<CertificateDer<'static>>) -> Result<rustls::RootCertStore, Error> {
    let mut store = rustls::RootCertStore::empty();
    for root in roots {
        store.add(root)?;
    }
    if store.is_empty() {
        return Err("no trust anchors supplied".into());
    }
    Ok(store)
}
use std::sync::Arc;
pub(crate) const ALPN: &[u8] = b"velark/1";
pub fn client(
    id: Identity,
    roots: Vec<CertificateDer<'static>>,
) -> Result<quinn::ClientConfig, Error> {
    let mut tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(trust(roots)?)
        .with_client_auth_cert(id.chain, id.key)?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.resumption = rustls::client::Resumption::disabled();
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)?;
    let mut c = quinn::ClientConfig::new(Arc::new(crypto));
    c.transport_config(crate::transport::config());
    Ok(c)
}
#[allow(
    deprecated,
    reason = "Termux uses the Quinn ring backend, which lacks post-quantum key exchange"
)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
pub fn server(
    id: Identity,
    roots: Vec<CertificateDer<'static>>,
) -> Result<quinn::ServerConfig, Error> {
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(trust(roots)?),
        provider(),
    )
    .build()?;
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(id.chain, id.key)?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.send_tls13_tickets = 0;
    tls.max_early_data_size = 0;
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)?;
    let mut c = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    c.transport_config(crate::transport::config())
        .max_incoming(64)
        .incoming_buffer_size(16384)
        .incoming_buffer_size_total(512 * 1024);
    Ok(c)
}
