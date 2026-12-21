use quinn::TransportConfig;
use std::sync::Arc;
/// Transport defaults for short-lived interactive data.
pub fn config() -> Arc<TransportConfig> {
    let mut c = TransportConfig::default();
    c.max_idle_timeout(Some(quinn::VarInt::from_u32(15000).into()));
    c.datagram_receive_buffer_size(Some(128 * 1024))
        .datagram_send_buffer_size(32 * 1024)
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(8u32.into())
        .stream_receive_window(65536u32.into())
        .receive_window(262144u32.into())
        .send_window(262144);
    Arc::new(c)
}
use crate::tls::{self, Error, Identity};
use quinn::{Endpoint, rustls::pki_types::CertificateDer};
use std::{net::SocketAddr, time::Duration};
const HANDSHAKE: Duration = Duration::from_secs(5);
pub struct Client(Endpoint);
impl Client {
    pub fn bind(
        addr: SocketAddr,
        id: Identity,
        roots: Vec<CertificateDer<'static>>,
    ) -> Result<Self, Error> {
        let config = tls::client(id, roots)?;
        let mut ep = Endpoint::client(addr)?;
        ep.set_default_client_config(config);
        Ok(Self(ep))
    }
    pub async fn connect(&self, addr: SocketAddr, name: &str) -> Result<quinn::Connection, Error> {
        validate(tokio::time::timeout(HANDSHAKE, self.0.connect(addr, name)?).await??)
    }
}
pub struct Listener(Endpoint);
impl Listener {
    pub fn bind(
        addr: SocketAddr,
        id: Identity,
        roots: Vec<CertificateDer<'static>>,
    ) -> Result<Self, Error> {
        Ok(Self(Endpoint::server(tls::server(id, roots)?, addr)?))
    }
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.0.local_addr()
    }
    pub async fn accept(&self) -> Result<quinn::Connection, Error> {
        loop {
            let incoming = self.0.accept().await.ok_or("listener closed")?;
            if !incoming.remote_address_validated() {
                if incoming.may_retry() {
                    incoming.retry().map_err(|_| "retry failed")?;
                } else {
                    incoming.refuse();
                }
                continue;
            }
            return validate(tokio::time::timeout(HANDSHAKE, incoming.accept()?).await??);
        }
    }
}
/// Obtain the peer leaf from a completed rustls handshake for application authorization.
pub fn peer_leaf(conn: &quinn::Connection) -> Option<CertificateDer<'static>> {
    let chain = conn
        .peer_identity()?
        .downcast::<Vec<CertificateDer<'static>>>()
        .ok()?;
    chain.first().cloned()
}
fn validate(conn: quinn::Connection) -> Result<quinn::Connection, Error> {
    let data = conn
        .handshake_data()
        .ok_or("missing handshake")?
        .downcast::<quinn::crypto::rustls::HandshakeData>()
        .map_err(|_| "missing TLS metadata")?;
    if data.protocol.as_deref() != Some(tls::ALPN)
        || peer_leaf(&conn).is_none()
        || conn.max_datagram_size().is_none()
    {
        conn.close(1u32.into(), b"incompatible session");
        return Err("incompatible Velark peer".into());
    }
    Ok(conn)
}
