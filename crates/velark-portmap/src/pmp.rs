//! PCP (RFC 6887) and its forerunner NAT-PMP (RFC 6886): one datagram each way to the
//! gateway. The socket is connected, so only the gateway's replies come through.
use crate::{Error, Granted, Net, Wish};
use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    net::{Ipv4Addr, Ipv6Addr, SocketAddrV4},
    time::Duration,
};
use tokio::{net::UdpSocket, time::timeout};

pub const PORT: u16 = 5351;
const UDP: u8 = 17;
/// PCP's largest message.
const MAX: usize = 1100;

async fn connect(gateway: SocketAddrV4) -> Result<UdpSocket, Error> {
    let bind = if gateway.ip().is_loopback() {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let socket = UdpSocket::bind((bind, 0)).await?;
    socket.connect(gateway).await?;
    Ok(socket)
}

/// Send until `accept` likes a reply. Other datagrams are passed over.
async fn ask<T>(
    socket: &UdpSocket,
    request: &[u8],
    waits: &[Duration],
    accept: impl Fn(&[u8]) -> Option<T>,
) -> Result<T, Error> {
    let mut buf = [0; MAX];
    for wait in waits {
        // An error here or below mostly means that nothing listens there.
        socket.send(request).await.map_err(|_| Error::NoRouter)?;
        let answer = async {
            loop {
                let n = socket.recv(&mut buf).await?;
                if let Some(found) = accept(&buf[..n]) {
                    return Ok::<T, std::io::Error>(found);
                }
            }
        };
        match timeout(*wait, answer).await {
            Ok(found) => return found.map_err(|_| Error::NoRouter),
            Err(_) => continue,
        }
    }
    Err(Error::NoRouter)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Hard to guess, so that nobody who did not see the request can answer it. The standard
/// library keys its hasher from the system's randomness.
fn nonce() -> [u8; 12] {
    let mut out = [0; 12];
    for part in out.chunks_mut(8) {
        let number = RandomState::new().build_hasher().finish().to_be_bytes();
        part.copy_from_slice(&number[..part.len()]);
    }
    out
}

/// One PCP mapping. Its nonce is what allows renewing and removing it.
pub struct Pcp {
    gateway: SocketAddrV4,
    nonce: [u8; 12],
    /// What we had last, asked for again.
    ip: Ipv4Addr,
}

struct Reply {
    result: u8,
    seconds: u32,
    port: u16,
    ip: Ipv6Addr,
}

impl Pcp {
    pub fn new(gateway: SocketAddrV4) -> Self {
        Self {
            gateway,
            nonce: nonce(),
            ip: Ipv4Addr::UNSPECIFIED,
        }
    }

    async fn exchange(
        &self,
        net: &Net,
        local_port: u16,
        seconds: u32,
        port: u16,
    ) -> Result<Reply, Error> {
        let socket = connect(self.gateway).await?;
        let std::net::IpAddr::V4(me) = socket.local_addr()?.ip() else {
            return Err(Error::NoRouter);
        };
        let mut request = vec![2, 1, 0, 0];
        request.extend(seconds.to_be_bytes());
        request.extend(me.to_ipv6_mapped().octets());
        request.extend(self.nonce);
        request.extend([UDP, 0, 0, 0]);
        request.extend(local_port.to_be_bytes());
        request.extend(port.to_be_bytes());
        request.extend(self.ip.to_ipv6_mapped().octets());
        ask(&socket, &request, &net.tries, |b| {
            // A gateway that only knows NAT-PMP says so in its own version, 0.
            if b.len() >= 4 && b[0] == 0 && u16_at(b, 2)? == 1 {
                return Some(Err(Error::NoRouter));
            }
            // Also errors are only taken in full, with the nonce.
            if b.len() < 60 || b[0] != 2 || b[1] != 0x81 {
                return None;
            }
            let ours = b[24..36] == self.nonce && b[36] == UDP && u16_at(b, 40)? == local_port;
            if !ours {
                return None;
            }
            let ip: [u8; 16] = b[44..60].try_into().ok()?;
            Some(Ok(Reply {
                result: b[3],
                seconds: u32_at(b, 4)?,
                port: u16_at(b, 42)?,
                ip: ip.into(),
            }))
        })
        .await?
    }

    pub async fn map(&mut self, net: &Net, wish: Wish, port: u16) -> Result<Granted, Error> {
        let reply = self
            .exchange(net, wish.local_port, wish.seconds, port)
            .await;
        let new = self.ip.is_unspecified();
        if new && reply.as_ref().is_err_and(|e| *e == Error::NoRouter) {
            // The reply may be what was lost, so take back what may have been made. Not at
            // a renewal, where that would remove a forward that works.
            let _ = self.forget(wish.local_port).await;
        }
        let reply = reply?;
        if reply.result != 0 {
            return Err(Error::Refused(reply.result.into()));
        }
        let ip = reply.ip.to_ipv4_mapped();
        let ip = ip.ok_or(Error::BadReply("an address that is not IPv4"))?;
        if reply.port == 0 || reply.seconds == 0 {
            return Err(Error::BadReply("an empty mapping"));
        }
        self.ip = ip;
        Ok(Granted {
            ip,
            port: reply.port,
            seconds: reply.seconds,
        })
    }

    /// Ask for removal without waiting for the answer.
    async fn forget(&self, local_port: u16) -> Result<(), Error> {
        let once = Net {
            tries: vec![Duration::ZERO],
            ..Net::real()
        };
        self.exchange(&once, local_port, 0, 0).await.map(|_| ())
    }

    pub async fn unmap(&self, net: &Net, wish: Wish) -> Result<(), Error> {
        match self.exchange(net, wish.local_port, 0, 0).await?.result {
            0 => Ok(()),
            code => Err(Error::Refused(code.into())),
        }
    }
}

/// A NAT-PMP reply to `opcode` of at least `length` bytes, its result checked.
async fn natpmp(
    net: &Net,
    socket: &UdpSocket,
    request: &[u8],
    length: usize,
    local_port: Option<u16>,
) -> Result<Vec<u8>, Error> {
    let opcode = request[1];
    let waits = &net.tries[..net.tries.len().saturating_sub(1).max(1)];
    ask(socket, request, waits, |b| {
        if b.len() < 8 || b[0] != 0 || b[1] != opcode | 0x80 {
            return None;
        }
        match u16_at(b, 2)? {
            0 => {}
            code => return Some(Err(Error::Refused(code))),
        }
        let ours = b.len() >= length && local_port.is_none_or(|p| u16_at(b, 8) == Some(p));
        ours.then(|| Ok(b.to_vec()))
    })
    .await?
}

fn mapping_request(local_port: u16, port: u16, seconds: u32) -> Vec<u8> {
    let mut request = vec![0, 1, 0, 0];
    request.extend(local_port.to_be_bytes());
    request.extend(port.to_be_bytes());
    request.extend(seconds.to_be_bytes());
    request
}

pub async fn natpmp_map(
    net: &Net,
    gateway: SocketAddrV4,
    wish: Wish,
    port: u16,
) -> Result<Granted, Error> {
    let socket = connect(gateway).await?;
    // The address first, so that nothing is made if the gateway does not answer.
    let b = natpmp(net, &socket, &[0, 0], 12, None).await?;
    let ip = Ipv4Addr::new(b[8], b[9], b[10], b[11]);
    if !crate::is_public(ip) {
        return Err(Error::NotPublic(ip));
    }
    let request = mapping_request(wish.local_port, port, wish.seconds);
    let b = natpmp(net, &socket, &request, 16, Some(wish.local_port)).await?;
    let (port, seconds) = (u16_at(&b, 10), u32_at(&b, 12));
    match (port, seconds) {
        (Some(port @ 1..), Some(seconds @ 1..)) => Ok(Granted { ip, port, seconds }),
        _ => Err(Error::BadReply("an empty mapping")),
    }
}

/// The local port is never 0 here, which would remove every mapping of this computer.
pub async fn natpmp_unmap(net: &Net, gateway: SocketAddrV4, wish: Wish) -> Result<(), Error> {
    let socket = connect(gateway).await?;
    let request = mapping_request(wish.local_port, 0, 0);
    natpmp(net, &socket, &request, 16, Some(wish.local_port))
        .await
        .map(|_| ())
}
