//! The application already has a validated server path for signalling.
use crate::usable;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};
use velark_sys::Hmac;

const QUERY: u8 = 0x51;
const ANSWER: u8 = 0x52;
const LIFETIME: u64 = 10;

/// Stateless discovery on the server's existing UDP socket.
pub struct Mirror(Hmac);

impl Mirror {
    /// Use a fresh random server-only key and seconds since server start.
    pub fn new(key: [u8; 32]) -> Self {
        Self(Hmac::new(&key))
    }

    /// Issue a query for a return address already validated by the transport.
    /// Deliver over that session. Never issue in response to a raw datagram.
    pub fn issue(&self, now: Duration, validated: SocketAddr) -> Option<[u8; 41]> {
        if !usable(validated) {
            return None;
        }
        let mut query = [0; 41];
        query[0] = QUERY;
        query[1..9].copy_from_slice(&now.as_secs().to_be_bytes());
        let tag = self.0.sign(&[&binding(&query, validated)]);
        query[9..].copy_from_slice(tag.as_ref());
        Some(query)
    }

    /// Answer only to the source of a complete, unexpired query.
    pub fn receive(&self, now: Duration, from: SocketAddr, data: &[u8]) -> Option<[u8; 36]> {
        let query: &[u8; 41] = data.try_into().ok()?;
        let issued = u64::from_be_bytes(query[1..9].try_into().ok()?);
        if query[0] != QUERY || !usable(from) || now.as_secs().checked_sub(issued)? >= LIFETIME {
            return None;
        }
        if !self.0.verify(&[&binding(query, from)], &query[9..]) {
            return None;
        }
        let mut reply = [0; 36];
        reply[0] = ANSWER;
        reply[1..17].copy_from_slice(&query[9..25]);
        reply[17..].copy_from_slice(&address(from));
        Some(reply)
    }

    /// Match a reply received from the expected server to the outstanding query.
    pub fn observed(query: &[u8; 41], data: &[u8]) -> Option<SocketAddr> {
        let reply: &[u8; 36] = data.try_into().ok()?;
        if reply[0] != ANSWER || reply[1..17] != query[9..25] {
            return None;
        }
        let ip = match reply[17] {
            4 if reply[22..34] == [0; 12] => {
                IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(&reply[18..22]).ok()?))
            }
            6 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&reply[18..34]).ok()?)),
            _ => return None,
        };
        let addr = SocketAddr::new(ip, u16::from_be_bytes([reply[34], reply[35]]));
        usable(addr).then_some(addr)
    }
}

fn binding(query: &[u8; 41], addr: SocketAddr) -> [u8; 28] {
    let mut input = [0; 28];
    input[..9].copy_from_slice(&query[..9]);
    input[9..].copy_from_slice(&address(addr));
    input
}

fn address(addr: SocketAddr) -> [u8; 19] {
    let mut bytes = [0; 19];
    match addr.ip() {
        IpAddr::V4(ip) => {
            bytes[0] = 4;
            bytes[1..5].copy_from_slice(&ip.octets());
        }
        IpAddr::V6(ip) => {
            bytes[0] = 6;
            bytes[1..17].copy_from_slice(&ip.octets());
        }
    }
    bytes[17..].copy_from_slice(&addr.port().to_be_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_current_token_from_the_validated_socket_gets_an_answer() {
        let mirror = Mirror::new([19; 32]);
        let now = Duration::from_secs(30);
        for host in ["192.0.2.1:5000", "[2001:db8::1]:6000"] {
            let a = host.parse().unwrap();
            let q = mirror.issue(now, a).unwrap();
            let reply = mirror.receive(now, a, &q).unwrap();
            assert!(reply.len() <= q.len());
            assert_eq!(Mirror::observed(&q, &reply), Some(a));
            let other = mirror.issue(now + Duration::from_secs(1), a).unwrap();
            assert_eq!(Mirror::observed(&other, &reply), None);
            let mut moved = a;
            moved.set_port(9000);
            for wrong in [
                moved,
                "192.0.2.2:5000".parse().unwrap(),
                "[2001:db8::2]:6000".parse().unwrap(),
            ] {
                assert!(mirror.receive(now, wrong, &q).is_none());
            }
            for t in [0, 29, 40, u64::MAX] {
                assert!(mirror.receive(Duration::from_secs(t), a, &q).is_none());
            }
            for i in 0..q.len() {
                let mut bad = q;
                bad[i] ^= 1;
                assert!(mirror.receive(now, a, &bad).is_none());
                assert!(mirror.receive(now, a, &q[..i]).is_none());
            }
            for i in 0..reply.len() {
                assert!(Mirror::observed(&q, &reply[..i]).is_none());
            }
            assert!(mirror.receive(now, a, &[0; 42]).is_none());
            assert!(mirror.receive(now, a, &reply).is_none());
        }
    }
}
