use velark::tls::Identity;
pub fn identity() -> Identity {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    Identity {
        chain: vec![cert.cert.der().clone()],
        key: quinn::rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der())
            .into(),
    }
}
