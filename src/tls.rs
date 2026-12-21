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
const ALPN: &[u8] = b"velark/1";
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
