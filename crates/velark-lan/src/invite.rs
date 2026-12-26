//! An invite: one word with where the host is, its key, and if wished the password.
use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};
use velark_native::PublicKey;

const PREFIX: &str = "vln";
const VERSION: u8 = 1;
/// The most addresses an invite holds.
pub const MOST: usize = 4;
pub const MOST_PASSWORD: usize = 64;
/// No i, l, o or u, which are read wrongly, and no punctuation that a chat would format.
const DIGITS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub addresses: Vec<SocketAddr>,
    pub key: PublicKey,
    /// Empty if whoever is invited learns the password some other way.
    pub password: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damaged;
impl fmt::Display for Damaged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("this invite is not complete or was mistyped. Copy the whole of it again")
    }
}
impl std::error::Error for Damaged {}

impl fmt::Display for Invite {
    /// Addresses past the first [`MOST`] and a too long password are cut.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let addresses = &self.addresses[..self.addresses.len().min(MOST)];
        let password = self.password.as_bytes();
        let password = &password[..password.len().min(MOST_PASSWORD)];
        let mut bytes = vec![VERSION, addresses.len() as u8];
        for address in addresses {
            write_address(&mut bytes, address);
        }
        bytes.extend(self.key);
        bytes.push(password.len() as u8);
        bytes.extend(password);
        bytes.extend(crc32(&bytes).to_be_bytes());
        write!(f, "{PREFIX}{}", base32(&bytes))
    }
}

impl std::str::FromStr for Invite {
    type Err = Damaged;
    /// Spaces, line breaks and punctuation that came along are ignored.
    fn from_str(text: &str) -> Result<Self, Damaged> {
        let text: String = text
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(400)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let digits = text.strip_prefix(PREFIX).ok_or(Damaged)?;
        let bytes = unbase32(digits).ok_or(Damaged)?;
        let (body, sum) = bytes.split_last_chunk::<4>().ok_or(Damaged)?;
        if crc32(body) != u32::from_be_bytes(*sum) {
            return Err(Damaged);
        }
        let mut rest = body;
        let [version, count] = take(&mut rest).ok_or(Damaged)?;
        if version != VERSION || !(1..=MOST).contains(&usize::from(count)) {
            return Err(Damaged);
        }
        let mut addresses = Vec::new();
        for _ in 0..count {
            addresses.push(read_address(&mut rest).ok_or(Damaged)?);
        }
        let key = take(&mut rest).ok_or(Damaged)?;
        let [length] = take(&mut rest).ok_or(Damaged)?;
        if rest.len() != usize::from(length) || rest.len() > MOST_PASSWORD {
            return Err(Damaged);
        }
        let password = std::str::from_utf8(rest).map_err(|_| Damaged)?.to_owned();
        Ok(Self {
            addresses,
            key,
            password,
        })
    }
}

/// What a friend's own address starts with, as a word to send to the host of a door.
const KNOCK: &str = "knk";

pub fn code(at: SocketAddr) -> String {
    let mut bytes = vec![VERSION];
    write_address(&mut bytes, &at);
    bytes.extend(crc32(&bytes).to_be_bytes());
    format!("{KNOCK}{}", base32(&bytes))
}

/// Spaces and punctuation that came along are ignored.
pub fn read_code(text: &str) -> Result<SocketAddr, Damaged> {
    let text: String = text
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(100)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let digits = text.strip_prefix(KNOCK).ok_or(Damaged)?;
    let bytes = unbase32(digits).ok_or(Damaged)?;
    let (body, sum) = bytes.split_last_chunk::<4>().ok_or(Damaged)?;
    if crc32(body) != u32::from_be_bytes(*sum) {
        return Err(Damaged);
    }
    let mut rest = body;
    let [version] = take(&mut rest).ok_or(Damaged)?;
    let at = read_address(&mut rest).ok_or(Damaged)?;
    (version == VERSION && rest.is_empty())
        .then_some(at)
        .ok_or(Damaged)
}

pub(crate) fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (first, after) = rest.split_first_chunk::<N>()?;
    *rest = after;
    Some(*first)
}

pub(crate) fn write_address(bytes: &mut Vec<u8>, address: &SocketAddr) {
    match address.ip() {
        IpAddr::V4(ip) => {
            bytes.push(4);
            bytes.extend(ip.octets());
        }
        IpAddr::V6(ip) => {
            bytes.push(6);
            bytes.extend(ip.octets());
        }
    }
    bytes.extend(address.port().to_be_bytes());
}

pub(crate) fn read_address(rest: &mut &[u8]) -> Option<SocketAddr> {
    let [family] = take(rest)?;
    let ip = match family {
        4 => IpAddr::V4(Ipv4Addr::from(take::<4>(rest)?)),
        6 => IpAddr::V6(Ipv6Addr::from(take::<16>(rest)?)),
        _ => return None,
    };
    Some(SocketAddr::new(ip, u16::from_be_bytes(take(rest)?)))
}

pub(crate) fn base32(bytes: &[u8]) -> String {
    let mut text = String::new();
    let (mut held, mut bits) = (0u32, 0);
    for &byte in bytes {
        held = (held << 8 | u32::from(byte)) & 0xfff;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            text.push(char::from(DIGITS[(held >> bits & 31) as usize]));
        }
    }
    if bits > 0 {
        text.push(char::from(DIGITS[(held << (5 - bits) & 31) as usize]));
    }
    text
}

fn unbase32(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let (mut held, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let value = DIGITS.iter().position(|&d| d == c)?;
        held = (held << 5 | value as u32) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
        }
    }
    Some(bytes)
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| {
            c >> 1 ^ (0xedb8_8320 & (c & 1).wrapping_neg())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_brings_an_address_back() {
        let at: SocketAddr = "192.0.2.7:7777".parse().unwrap();
        let text = code(at);
        assert_eq!(read_code(&format!(" {} .", text.to_uppercase())), Ok(at));
        assert_eq!(read_code(&text[..text.len() - 2]), Err(Damaged));
        assert_eq!(read_code("knk"), Err(Damaged));
    }

    #[test]
    fn comes_back_as_it_was_and_damage_is_noticed() {
        let invite = Invite {
            addresses: vec![
                "192.0.2.7:7777".parse().unwrap(),
                "[2001:db8::1]:9".parse().unwrap(),
            ],
            key: [9; 32],
            password: "open sesame".into(),
        };
        let text = invite.to_string();
        assert_eq!(text.parse(), Ok(invite.clone()));
        let spaced = format!(" {}\n{}. ", &text[..10], &text[10..]).to_uppercase();
        assert_eq!(spaced.parse(), Ok(invite));
        for end in 0..text.len() {
            assert_eq!(text[..end].parse::<Invite>(), Err(Damaged));
        }
        let mut changed = text.into_bytes();
        changed[20] = if changed[20] == b'0' { b'1' } else { b'0' };
        let changed = String::from_utf8(changed).unwrap();
        assert_eq!(changed.parse::<Invite>(), Err(Damaged));
    }
}
