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
