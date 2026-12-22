//! Noise IK through `snow`, plus the stateless address-validation cookie.
use crate::wire::{MAX_DATAGRAM, PKT_COOKIE, PKT_INIT, PKT_RESPONSE, Reader};
use ring::hmac;
use snow::{
    HandshakeState,
    params::DHChoice,
    resolvers::{CryptoResolver, DefaultResolver},
};
use std::net::{IpAddr, SocketAddr};
use zeroize::Zeroizing;

const PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
const LABEL: &[u8] = b"velark-native/1";
const MAGIC: [u8; 4] = [PKT_INIT, b'V', b'N', 1];
/// Type, magic, client connection id, random nonce.
const PREFIX: usize = 16;
/// Issue time and HMAC-SHA256.
pub(crate) const COOKIE: usize = 36;
const COOKIE_LIFETIME: u32 = 10;
/// e (32), encrypted s (48), empty payload tag (16).
const MSG1: usize = 96;
/// e (32), encrypted 4-byte connection id (20).
const MSG2: usize = 52;
pub(crate) const RESPONSE: usize = 5 + MSG2;
pub(crate) const COOKIE_REPLY: usize = 13 + COOKIE;

/// An X25519 public key, provisioned out of band.
pub type PublicKey = [u8; 32];

/// A static X25519 key pair.
#[derive(Clone)]
pub struct Identity {
    private: Zeroizing<[u8; 32]>,
    public: PublicKey,
}
impl Identity {
    /// Generate a key pair from the operating system's random source.
    pub fn generate() -> Result<Self, snow::Error> {
        let pair = snow::Builder::new(PATTERN.parse()?).generate_keypair()?;
        let bytes = Zeroizing::new(pair.private);
        let private: [u8; 32] = bytes[..].try_into().map_err(|_| snow::Error::Input)?;
        Ok(Self::from_private(private))
    }
    /// Restore an identity from its stored private key.
    pub fn from_private(private: [u8; 32]) -> Self {
        let private = Zeroizing::new(private);
        let mut dh = DefaultResolver
            .resolve_dh(&DHChoice::Curve25519)
            .expect("X25519 is compiled in");
        dh.set(&private[..]);
        let mut public = [0; 32];
        public.copy_from_slice(dh.pubkey());
        Self { private, public }
    }
    pub fn public(&self) -> PublicKey {
        self.public
    }
    /// Exposes the private key for storage. Handle with care.
    pub fn private(&self) -> &[u8; 32] {
        &self.private
    }
}
impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity").finish_non_exhaustive()
    }
}

/// Output of a finished handshake.
pub(crate) struct Keys {
    pub send: Zeroizing<[u8; 32]>,
    pub recv: Zeroizing<[u8; 32]>,
    pub transcript: Vec<u8>,
    pub remote_cid: u32,
}
fn finish(mut noise: HandshakeState, remote_cid: u32) -> Keys {
    let transcript = noise.get_handshake_hash().to_vec();
    let (a, b) = noise.dangerously_get_raw_split();
    let (a, b) = (Zeroizing::new(a), Zeroizing::new(b));
    let (send, recv) = if noise.is_initiator() { (a, b) } else { (b, a) };
    Keys {
        send,
        recv,
        transcript,
        remote_cid,
    }
}

fn prologue(prefix: &[u8]) -> Vec<u8> {
    [LABEL, prefix].concat()
}

pub(crate) struct Initiator {
    noise: HandshakeState,
    /// Complete padded INIT packet, resent verbatim apart from its cookie.
    pub packet: Box<[u8; MAX_DATAGRAM]>,
    remote_cid: Option<u32>,
}
impl Initiator {
    pub fn new(
        id: &Identity,
        peer: &PublicKey,
        cid: u32,
        nonce: [u8; 8],
    ) -> Result<Self, snow::Error> {
        let mut packet = Box::new([0; MAX_DATAGRAM]);
        packet[..4].copy_from_slice(&MAGIC);
        packet[4..8].copy_from_slice(&cid.to_be_bytes());
        packet[8..PREFIX].copy_from_slice(&nonce);
        let mut noise = snow::Builder::new(PATTERN.parse()?)
            .local_private_key(&id.private[..])?
            .remote_public_key(peer)?
            .prologue(&prologue(&packet[..PREFIX]))?
            .build_initiator()?;
        noise.write_message(&[], &mut packet[PREFIX + COOKIE..])?;
        Ok(Self {
            noise,
            packet,
            remote_cid: None,
        })
    }
    /// Install a cookie if the reply echoes this attempt's nonce.
    pub fn cookie(&mut self, datagram: &[u8]) -> bool {
        if datagram.len() != COOKIE_REPLY || datagram[5..13] != self.packet[8..PREFIX] {
            return false;
        }
        self.packet[PREFIX..PREFIX + COOKIE].copy_from_slice(&datagram[13..]);
        true
    }
    /// The next attempt comes from another address, which needs its own cookie.
    pub fn forget_cookie(&mut self) {
        self.packet[PREFIX..PREFIX + COOKIE].fill(0);
    }
    /// A forged response leaves the handshake able to accept the real one.
    pub fn response(&mut self, datagram: &[u8]) -> bool {
        self.response_cid(datagram).is_some()
    }
    fn response_cid(&mut self, datagram: &[u8]) -> Option<u32> {
        if datagram.len() != RESPONSE {
            return None;
        }
        let mut cid = [0; MSG2];
        let n = self.noise.read_message(&datagram[5..], &mut cid).ok()?;
        self.remote_cid = Some(u32::from_be_bytes(cid[..n].try_into().ok()?));
        self.remote_cid
    }
    pub fn finish(self) -> Option<Keys> {
        Some(finish(self.noise, self.remote_cid?))
    }
}

/// A syntactically valid INIT.
pub(crate) struct Init<'a> {
    pub cid: u32,
    pub nonce: [u8; 8],
    prefix: &'a [u8],
    cookie: &'a [u8],
    message: &'a [u8],
}
impl<'a> Init<'a> {
    pub fn parse(datagram: &'a [u8]) -> Option<Self> {
        // The full-size requirement keeps our replies far smaller than the request.
        if datagram.len() != MAX_DATAGRAM || datagram[..4] != MAGIC {
            return None;
        }
        let mut r = Reader(datagram);
        let prefix = r.bytes(PREFIX)?;
        Some(Self {
            cid: u32::from_be_bytes(prefix[4..8].try_into().ok()?),
            nonce: prefix[8..].try_into().ok()?,
            prefix,
            cookie: r.bytes(COOKIE)?,
            message: r.bytes(MSG1)?,
        })
    }
    /// Read the client's authenticated static key. This performs two X25519 operations.
    pub fn respond(&self, id: &Identity) -> Option<Responder> {
        let mut noise = snow::Builder::new(PATTERN.parse().ok()?)
            .local_private_key(&id.private[..])
            .ok()?
            .prologue(&prologue(self.prefix))
            .ok()?
            .build_responder()
            .ok()?;
        noise.read_message(self.message, &mut [0; MSG1]).ok()?;
        let peer = noise.get_remote_static()?.try_into().ok()?;
        Some(Responder {
            noise,
            peer,
            client_cid: self.cid,
        })
    }
}

pub(crate) struct Responder {
    noise: HandshakeState,
    pub peer: PublicKey,
    client_cid: u32,
}
impl Responder {
    pub fn accept(mut self, cid: u32) -> Option<([u8; RESPONSE], Keys)> {
        let mut out = [0; RESPONSE];
        out[0] = PKT_RESPONSE;
        out[1..5].copy_from_slice(&self.client_cid.to_be_bytes());
        let n = self
            .noise
            .write_message(&cid.to_be_bytes(), &mut out[5..])
            .ok()?;
        debug_assert_eq!(n, MSG2);
        Some((out, finish(self.noise, self.client_cid)))
    }
}

/// Issues cookies bound to a source address without storing anything per client.
pub(crate) struct CookieJar(hmac::Key);
impl CookieJar {
    pub fn new(key: &[u8; 32]) -> Self {
        Self(hmac::Key::new(hmac::HMAC_SHA256, key))
    }
    fn input(from: SocketAddr, init: &Init<'_>, time: [u8; 4]) -> [u8; 34] {
        let mut b = [0; 34];
        let ip = match from.ip() {
            IpAddr::V4(v4) => v4.to_ipv6_mapped(),
            IpAddr::V6(v6) => v6,
        };
        b[..16].copy_from_slice(&ip.octets());
        b[16..18].copy_from_slice(&from.port().to_be_bytes());
        b[18..22].copy_from_slice(&init.cid.to_be_bytes());
        b[22..30].copy_from_slice(&init.nonce);
        b[30..].copy_from_slice(&time);
        b
    }
    pub fn issue(&self, from: SocketAddr, init: &Init<'_>, secs: u32) -> [u8; COOKIE_REPLY] {
        let time = secs.to_be_bytes();
        let tag = hmac::sign(&self.0, &Self::input(from, init, time));
        let mut out = [0; COOKIE_REPLY];
        out[0] = PKT_COOKIE;
        out[1..5].copy_from_slice(&init.cid.to_be_bytes());
        out[5..13].copy_from_slice(&init.nonce);
        out[13..17].copy_from_slice(&time);
        out[17..].copy_from_slice(tag.as_ref());
        out
    }
    pub fn valid(&self, from: SocketAddr, init: &Init<'_>, secs: u32) -> bool {
        let Some((time, tag)) = init.cookie.split_first_chunk::<4>() else {
            return false;
        };
        let age = secs.checked_sub(u32::from_be_bytes(*time));
        age.is_some_and(|a| a <= COOKIE_LIFETIME)
            && hmac::verify(&self.0, &Self::input(from, init, *time), tag).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutual_handshake_agrees_and_survives_forgeries() {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        assert_eq!(Identity::from_private(*a.private()).public(), a.public());
        let mut i = Initiator::new(&a, &b.public(), 5, [9; 8]).unwrap();
        let r = Init::parse(&i.packet[..]).unwrap().respond(&b).unwrap();
        assert_eq!(r.peer, a.public());
        let (response, rk) = r.accept(77).unwrap();
        for byte in 5..RESPONSE {
            let mut bad = response;
            bad[byte] ^= 1;
            assert!(!i.response(&bad));
        }
        assert!(i.response(&response));
        let ik = i.finish().unwrap();
        assert_eq!((ik.remote_cid, rk.remote_cid), (77, 5));
        assert_eq!(*ik.send, *rk.recv);
        assert_eq!(*ik.recv, *rk.send);
        assert_ne!(*ik.send, *ik.recv);
        assert_eq!(ik.transcript, rk.transcript);
    }

    #[test]
    fn wrong_server_key_or_altered_prefix_fails() {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let i = Initiator::new(&a, &a.public(), 5, [9; 8]).unwrap();
        assert!(Init::parse(&i.packet[..]).unwrap().respond(&b).is_none());
        let mut i = Initiator::new(&a, &b.public(), 5, [9; 8]).unwrap();
        i.packet[4] ^= 1;
        assert!(Init::parse(&i.packet[..]).unwrap().respond(&b).is_none());
        assert!(Init::parse(&i.packet[..MAX_DATAGRAM - 1]).is_none());
    }

    #[test]
    fn cookies_bind_address_attempt_and_time() {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let jar = CookieJar::new(&[1; 32]);
        let from: SocketAddr = "192.0.2.1:9".parse().unwrap();
        let mut i = Initiator::new(&a, &b.public(), 5, [9; 8]).unwrap();
        assert!(!jar.valid(from, &Init::parse(&i.packet[..]).unwrap(), 0));
        let reply = jar.issue(from, &Init::parse(&i.packet[..]).unwrap(), 50);
        let mut stray = reply;
        stray[6] ^= 1;
        assert!(!i.cookie(&stray));
        assert!(i.cookie(&reply));
        let init = Init::parse(&i.packet[..]).unwrap();
        assert!(jar.valid(from, &init, 50) && jar.valid(from, &init, 60));
        assert!(!jar.valid(from, &init, 61) && !jar.valid(from, &init, 49));
        assert!(!jar.valid("192.0.2.1:10".parse().unwrap(), &init, 50));
        assert!(!jar.valid("192.0.2.2:9".parse().unwrap(), &init, 50));
        assert!(!CookieJar::new(&[2; 32]).valid(from, &init, 50));
    }
}
