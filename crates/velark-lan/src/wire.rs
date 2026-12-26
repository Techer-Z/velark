//! What host and members tell each other. Every decoder is total: hostile input yields `None`.
use crate::invite::{read_address, take, write_address};
use std::net::SocketAddr;
use velark_native::PublicKey;

/// The longest message, well above a member with all its addresses.
pub const LONGEST: usize = 512;
/// The most addresses under which a member is tried.
pub const MOST_CANDIDATES: usize = 6;
pub const MOST_NAME: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Password,
    Banned,
    Locked,
    Full,
    Denied,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub id: u8,
    pub key: PublicKey,
    pub online: bool,
    pub name: String,
    /// Signs the probes between the one told and this member.
    pub probe_key: [u8; 16],
    pub candidates: Vec<SocketAddr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Join {
        password: String,
        name: String,
        candidates: Vec<SocketAddr>,
    },
    Leave,
    /// The host has yet to say yes.
    Pending,
    Refused(Refusal),
    Welcome {
        id: u8,
        subnet: [u8; 3],
        hub: bool,
        network: String,
    },
    Member(Member),
    /// All members have been told of.
    Listed,
    Gone(u8),
    Removed {
        banned: bool,
    },
    /// The host has taken note that we left.
    Left,
}

/// A name without what would upset a terminal, and not too long.
pub fn tidy(name: &str) -> String {
    let mut tidy = String::new();
    for c in name.trim().chars().filter(|c| !c.is_control()) {
        if tidy.len() + c.len_utf8() > MOST_NAME {
            break;
        }
        tidy.push(c);
    }
    tidy
}

fn text(bytes: &mut Vec<u8>, text: &str) {
    let mut end = text.len().min(64);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    bytes.push(end as u8);
    bytes.extend(&text.as_bytes()[..end]);
}
fn read_text(rest: &mut &[u8]) -> Option<String> {
    let [length] = take(rest)?;
    let length = usize::from(length);
    if length > 64 {
        return None;
    }
    let (text, after) = rest.split_at_checked(length)?;
    *rest = after;
    std::str::from_utf8(text).ok().map(str::to_owned)
}
fn addresses(bytes: &mut Vec<u8>, addresses: &[SocketAddr]) {
    let addresses = &addresses[..addresses.len().min(MOST_CANDIDATES)];
    bytes.push(addresses.len() as u8);
    for address in addresses {
        write_address(bytes, address);
    }
}
fn read_addresses(rest: &mut &[u8]) -> Option<Vec<SocketAddr>> {
    let [count] = take(rest)?;
    if usize::from(count) > MOST_CANDIDATES {
        return None;
    }
    (0..count).map(|_| read_address(rest)).collect()
}
fn flag(rest: &mut &[u8]) -> Option<bool> {
    match take(rest)? {
        [0] => Some(false),
        [1] => Some(true),
        _ => None,
    }
}

impl Message {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(64);
        match self {
            Self::Join {
                password,
                name,
                candidates,
            } => {
                b.push(1);
                text(&mut b, password);
                text(&mut b, name);
                addresses(&mut b, candidates);
            }
            Self::Leave => b.push(2),
            Self::Pending => b.push(3),
            Self::Refused(why) => b.extend([4, *why as u8]),
            Self::Welcome {
                id,
                subnet,
                hub,
                network,
            } => {
                b.extend([5, *id]);
                b.extend(subnet);
                b.push(u8::from(*hub));
                text(&mut b, network);
            }
            Self::Member(m) => {
                b.extend([6, m.id]);
                b.extend(m.key);
                b.push(u8::from(m.online));
                text(&mut b, &m.name);
                b.extend(m.probe_key);
                addresses(&mut b, &m.candidates);
            }
            Self::Listed => b.push(7),
            Self::Gone(id) => b.extend([8, *id]),
            Self::Removed { banned } => b.extend([9, u8::from(*banned)]),
            Self::Left => b.push(10),
        }
        b
    }

    pub fn from_bytes(mut rest: &[u8]) -> Option<Self> {
        let rest = &mut rest;
        let [kind] = take(rest)?;
        let message = match kind {
            1 => Self::Join {
                password: read_text(rest)?,
                name: read_text(rest)?,
                candidates: read_addresses(rest)?,
            },
            2 => Self::Leave,
            3 => Self::Pending,
            4 => Self::Refused(match take(rest)? {
                [0] => Refusal::Password,
                [1] => Refusal::Banned,
                [2] => Refusal::Locked,
                [3] => Refusal::Full,
                [4] => Refusal::Denied,
                _ => return None,
            }),
            5 => {
                let [id] = take(rest)?;
                Self::Welcome {
                    id,
                    subnet: take(rest)?,
                    hub: flag(rest)?,
                    network: read_text(rest)?,
                }
            }
            6 => {
                let [id] = take(rest)?;
                Self::Member(Member {
                    id,
                    key: take(rest)?,
                    online: flag(rest)?,
                    name: tidy(&read_text(rest)?),
                    probe_key: take(rest)?,
                    candidates: read_addresses(rest)?,
                })
            }
            7 => Self::Listed,
            8 => Self::Gone(take::<1>(rest)?[0]),
            9 => Self::Removed {
                banned: flag(rest)?,
            },
            10 => Self::Left,
            _ => return None,
        };
        rest.is_empty().then_some(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_comes_back_and_no_cut_one() {
        let member = Member {
            id: 3,
            key: [1; 32],
            online: true,
            name: "Bea".into(),
            probe_key: [2; 16],
            candidates: vec!["127.0.0.1:5".parse().unwrap(); MOST_CANDIDATES],
        };
        let all = [
            Message::Join {
                password: "p".repeat(64),
                name: "n".repeat(32),
                candidates: member.candidates.clone(),
            },
            Message::Leave,
            Message::Pending,
            Message::Refused(Refusal::Locked),
            Message::Welcome {
                id: 1,
                subnet: [10, 2, 3],
                hub: true,
                network: "us".into(),
            },
            Message::Member(member),
            Message::Listed,
            Message::Gone(9),
            Message::Removed { banned: true },
            Message::Left,
        ];
        for message in all {
            let bytes = message.to_bytes();
            assert!(bytes.len() <= LONGEST);
            assert_eq!(Message::from_bytes(&bytes).as_ref(), Some(&message));
            for end in 0..bytes.len() {
                assert_eq!(Message::from_bytes(&bytes[..end]), None, "{message:?}");
            }
        }
    }

    #[test]
    fn names_are_tidied() {
        assert_eq!(tidy(" a\x1b[2Jb\n "), "a[2Jb");
        assert_eq!(tidy(&"é".repeat(40)).len(), MOST_NAME);
    }
}
