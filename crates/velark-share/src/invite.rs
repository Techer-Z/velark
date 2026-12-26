//! An invite: one word with where the host is, its key, and the secret of one friend.
use crate::MAX_PORTS;
use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};

const PREFIX: &str = "vshare";
const VERSION: u8 = 1;
/// The most addresses an invite holds.
pub const MOST: usize = 4;
/// Lowercase and digits only, so that chat programs leave it alone. No i, l, o or u.
const DIGITS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
/// The most digits read, well over the longest invite.
const LONGEST: usize = 320;

#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// Where the host may be, the likeliest first. Never more than `MOST`.
    pub addrs: Vec<SocketAddr>,
    /// The host's public key.
    pub host: [u8; 32],
    /// The private key that the host lets in. Whoever has it is this friend.
    pub secret: [u8; 32],
    /// The ports of the shared TCP services, which the guest also takes if it can. At most
    /// `MAX_PORTS` of each kind.
    pub tcp: Vec<u16>,
    pub udp: Vec<u16>,
}
/// Without the secret, which does not belong into a log.
impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invite")
            .field("addrs", &self.addrs)
            .field("tcp", &self.tcp)
            .field("udp", &self.udp)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Broken {
    /// Cut short, or something was changed.
    Damaged,
    /// Whole, but of a version we do not know.
    Newer,
}
impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Damaged => "this invite is not complete or was mistyped. Copy all of it again",
            Self::Newer => "this invite is from a newer velark-share",
        })
    }
}
impl std::error::Error for Broken {}

impl Invite {
    pub fn to_text(&self) -> String {
        let addrs = &self.addrs[..self.addrs.len().min(MOST)];
        let mut bytes = vec![VERSION];
        for ports in [&self.tcp, &self.udp] {
            let ports = &ports[..ports.len().min(MAX_PORTS)];
            bytes.push(ports.len() as u8);
            bytes.extend(ports.iter().flat_map(|p| p.to_be_bytes()));
        }
        bytes.push(addrs.len() as u8);
        for addr in addrs {
            match addr.ip() {
                IpAddr::V4(ip) => {
                    bytes.push(4);
                    bytes.extend(ip.octets());
                }
                IpAddr::V6(ip) => {
                    bytes.push(6);
                    bytes.extend(ip.octets());
                }
            }
            bytes.extend(addr.port().to_be_bytes());
        }
        bytes.extend(self.host);
        bytes.extend(self.secret);
        bytes.extend(crc32(&bytes).to_be_bytes());
        format!("{PREFIX}{}", base32(&bytes))
    }

    /// Spaces, line breaks and punctuation that came along are ignored.
    pub fn from_text(text: &str) -> Result<Self, Broken> {
        let text: String = text
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(PREFIX.len() + LONGEST + 1)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let digits = text.strip_prefix(PREFIX).ok_or(Broken::Damaged)?;
        if digits.len() > LONGEST {
            return Err(Broken::Damaged);
        }
        let bytes = unbase32(digits).ok_or(Broken::Damaged)?;
        let (body, sum) = bytes.split_last_chunk::<4>().ok_or(Broken::Damaged)?;
        if crc32(body) != u32::from_be_bytes(*sum) {
            return Err(Broken::Damaged);
        }
        // Only now: a mistyped version is damage, not a newer program.
        match body.split_first() {
            Some((&VERSION, rest)) => Self::read(rest).ok_or(Broken::Damaged),
            Some(_) => Err(Broken::Newer),
            None => Err(Broken::Damaged),
        }
    }

    fn read(mut rest: &[u8]) -> Option<Self> {
        let port = |rest: &mut &[u8]| take::<2>(rest).map(u16::from_be_bytes);
        let ports = |rest: &mut &[u8]| {
            let count = usize::from(take::<1>(rest)?[0]);
            (count <= MAX_PORTS).then_some(())?;
            (0..count)
                .map(|_| port(rest).filter(|&p| p != 0))
                .collect::<Option<Vec<_>>>()
        };
        let tcp = ports(&mut rest)?;
        let udp = ports(&mut rest)?;
        let count = usize::from(take::<1>(&mut rest)?[0]);
        if !(1..=MOST).contains(&count) || (tcp.is_empty() && udp.is_empty()) {
            return None;
        }
        let mut addrs = Vec::with_capacity(count);
        for _ in 0..count {
            let ip: IpAddr = match take::<1>(&mut rest)?[0] {
                4 => Ipv4Addr::from(take::<4>(&mut rest)?).into(),
                6 => Ipv6Addr::from(take::<16>(&mut rest)?).into(),
                _ => return None,
            };
            let port = port(&mut rest)?;
            let broadcast = matches!(ip, IpAddr::V4(ip) if ip.is_broadcast());
            if port == 0 || ip.is_unspecified() || ip.is_multicast() || broadcast {
                return None;
            }
            addrs.push(SocketAddr::new(ip, port));
        }
        let host = take::<32>(&mut rest)?;
        let secret = take::<32>(&mut rest)?;
        rest.is_empty().then_some(Self {
            addrs,
            host,
            secret,
            tcp,
            udp,
        })
    }
}

fn take<const N: usize>(from: &mut &[u8]) -> Option<[u8; N]> {
    let (first, rest) = from.split_first_chunk::<N>()?;
    *from = rest;
    Some(*first)
}

fn base32(bytes: &[u8]) -> String {
    let (mut text, mut bits, mut have) = (String::new(), 0u32, 0);
    for &byte in bytes {
        bits = (bits << 8 | u32::from(byte)) & 0xffff;
        have += 8;
        while have >= 5 {
            have -= 5;
            text.push(char::from(DIGITS[(bits >> have) as usize & 31]));
        }
    }
    if have > 0 {
        text.push(char::from(DIGITS[(bits << (5 - have)) as usize & 31]));
    }
    text
}

fn unbase32(text: &str) -> Option<Vec<u8>> {
    let (mut bytes, mut bits, mut have) = (Vec::new(), 0u32, 0);
    for c in text.bytes() {
        let c = match c {
            b'i' | b'l' => b'1',
            b'o' => b'0',
            c => c,
        };
        let digit = DIGITS.iter().position(|&d| d == c)?;
        bits = (bits << 5 | digit as u32) & 0xfff;
        have += 5;
        if have >= 8 {
            have -= 8;
            bytes.push((bits >> have) as u8);
        }
    }
    (have < 5 && bits & ((1 << have) - 1) == 0).then_some(bytes)
}

/// CRC-32 against slips of the hand, not against somebody who makes up an invite.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            crc >> 1 ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_comes_back_and_a_damaged_one_does_not() {
        let sent = Invite {
            addrs: vec![
                "192.168.1.20:7000".parse().unwrap(),
                "[2001:db8::7]:7000".parse().unwrap(),
            ],
            host: [7; 32],
            secret: [200; 32],
            tcp: vec![25565],
            udp: vec![2456, 2457],
        };
        let text = sent.to_text();
        assert_eq!(Invite::from_text(&text), Ok(sent.clone()));
        let chatty = format!(" `{}`.\n", text.to_uppercase());
        assert_eq!(Invite::from_text(&chatty), Ok(sent.clone()));
        for end in 0..text.len() {
            assert_eq!(Invite::from_text(&text[..end]), Err(Broken::Damaged));
        }
        for at in 0..text.len() {
            let mut wrong = text.clone().into_bytes();
            wrong[at] = if wrong[at] == b'7' { b'8' } else { b'7' };
            let wrong = String::from_utf8(wrong).unwrap();
            assert!(Invite::from_text(&wrong).is_err(), "{at}");
        }
        assert!(!format!("{sent:?}").contains("secret"));
        assert!(Invite::from_text(&format!("{text}{}", "z".repeat(5000))).is_err());
    }
}
