//! QUIC endpoints with mandatory mutual TLS and optional peer leaf allowlists.
use crate::tls::{self, Error, Identity};
use quinn::{Endpoint, TransportConfig, rustls::pki_types::CertificateDer};
use std::{net::SocketAddr, sync::Arc, time::Duration};

const HANDSHAKE: Duration = Duration::from_secs(5);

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

/// Exact DER leaf certificates authorized in addition to normal TLS validation.
/// An empty list denies every peer. Provision these independently of the handshake.
#[derive(Default, Clone)]
pub struct PeerAllowlist(Arc<[CertificateDer<'static>]>);

impl PeerAllowlist {
    pub fn new(leaves: Vec<CertificateDer<'static>>) -> Self {
        Self(leaves.into())
    }

    fn permits(&self, leaf: &CertificateDer<'_>) -> bool {
        self.0
            .iter()
            .any(|expected| expected.as_ref() == leaf.as_ref())
    }
}

struct Bound {
    endpoint: Endpoint,
    peers: Option<PeerAllowlist>,
}
impl Bound {
    async fn handshake(&self, connecting: quinn::Connecting) -> Result<quinn::Connection, Error> {
        let conn = tokio::time::timeout(HANDSHAKE, connecting).await??;
        let protocol_ok = conn
            .handshake_data()
            .and_then(|d| d.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
            .is_some_and(|d| d.protocol.as_deref() == Some(tls::ALPN));
        let allowed = peer_leaf(&conn)
            .is_some_and(|leaf| self.peers.as_ref().is_none_or(|peers| peers.permits(&leaf)));
        if !protocol_ok || !allowed || conn.max_datagram_size().is_none() {
            conn.close(1u32.into(), b"session rejected");
            return Err("session rejected".into());
        }
        Ok(conn)
    }
}

pub struct Client(Bound);
impl Client {
    /// Trust any TLS-valid server under the supplied roots matching the DNS name.
    pub fn bind(
        addr: SocketAddr,
        id: Identity,
        roots: Vec<CertificateDer<'static>>,
    ) -> Result<Self, Error> {
        let config = tls::client(id, roots)?;
        let mut endpoint = Endpoint::client(addr)?;
        endpoint.set_default_client_config(config);
        Ok(Self(Bound {
            endpoint,
            peers: None,
        }))
    }

    /// Require an exact allowed leaf in addition to the server chain and DNS checks.
    pub fn bind_pinned(
        addr: SocketAddr,
        id: Identity,
        roots: Vec<CertificateDer<'static>>,
        peers: PeerAllowlist,
    ) -> Result<Self, Error> {
        let mut client = Self::bind(addr, id, roots)?;
        client.0.peers = Some(peers);
        Ok(client)
    }

    pub async fn connect(&self, addr: SocketAddr, name: &str) -> Result<quinn::Connection, Error> {
        self.0.handshake(self.0.endpoint.connect(addr, name)?).await
    }
}

pub struct Listener(Bound);
impl Listener {
    /// Trust any TLS-valid client under the supplied roots.
    pub fn bind(
        addr: SocketAddr,
        id: Identity,
        roots: Vec<CertificateDer<'static>>,
    ) -> Result<Self, Error> {
        let endpoint = Endpoint::server(tls::server(id, roots)?, addr)?;
        Ok(Self(Bound {
            endpoint,
            peers: None,
        }))
    }

    /// Require an exact allowed client leaf before returning the session.
    pub fn bind_pinned(
        addr: SocketAddr,
        id: Identity,
        roots: Vec<CertificateDer<'static>>,
        peers: PeerAllowlist,
    ) -> Result<Self, Error> {
        let mut listener = Self::bind(addr, id, roots)?;
        listener.0.peers = Some(peers);
        Ok(listener)
    }
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.0.endpoint.local_addr()
    }
    pub async fn accept(&self) -> Result<quinn::Connection, Error> {
        loop {
            let incoming = self.0.endpoint.accept().await.ok_or("listener closed")?;
            if !incoming.remote_address_validated() {
                if incoming.may_retry() {
                    incoming.retry().map_err(|_| "retry failed")?;
                } else {
                    incoming.refuse();
                }
                continue;
            }
            return self.0.handshake(incoming.accept()?).await;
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
