//! Finding out whether two members reach each other directly, and watching that they still
//! do. Until then, and again when it stops working, the host passes their datagrams on.
//!
//! Sessions are tied to an address of their own that stands for the member, not for a way to
//! it, so a change of way is not noticed above this.
use crate::wire::MOST_CANDIDATES;
use ring::hmac;
use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
};

/// What the first byte of a datagram says. The engine of the sessions uses 1, 2, 3, 0x40, 0x41.
pub const PROBE: u8 = 0xf0;
/// To the host: pass this on to the member named in the next byte.
pub const RELAY: u8 = 0xf1;
/// From the host: this comes from the member named in the next byte.
pub const RELAYED: u8 = 0xf2;

const PING: u8 = 0;
const PONG: u8 = 1;
const PROBE_LENGTH: usize = 28;

/// Often at first, to get through routers while both knock, then rarely.
const EAGER: Duration = Duration::from_millis(100);
const EAGER_FOR: Duration = Duration::from_secs(3);
const PATIENT: Duration = Duration::from_secs(3);
/// How often a way in use is asked whether it still works, and how long it may be silent.
const WATCH: Duration = Duration::from_millis(500);
const DEAD: Duration = Duration::from_millis(2500);
const MOST_ASKED: usize = 64;

/// The address that stands for member `id`. 240.0.0.0/4 is never on any network.
pub fn stand_in(id: u8) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::new(240, 0, 0, id), 1))
}
pub fn member_of(address: SocketAddr) -> Option<u8> {
    match address {
        SocketAddr::V4(v4) => match v4.ip().octets() {
            [240, 0, 0, id] => Some(id),
            _ => None,
        },
        SocketAddr::V6(_) => None,
    }
}

#[derive(Debug)]
pub struct Probe {
    pub pong: bool,
    pub from: u8,
    pub number: u64,
}
fn tag(key: &hmac::Key, head: &[u8], to: u8) -> hmac::Tag {
    let mut signed = [0; 13];
    signed[..12].copy_from_slice(&head[..12]);
    signed[12] = to;
    hmac::sign(key, &signed)
}
pub fn write_probe(key: &hmac::Key, probe: &Probe, to: u8) -> [u8; PROBE_LENGTH] {
    let mut p = [0; PROBE_LENGTH];
    p[0] = PROBE;
    p[1] = if probe.pong { PONG } else { PING };
    p[2] = probe.from;
    p[4..12].copy_from_slice(&probe.number.to_be_bytes());
    let tag = tag(key, &p, to);
    p[12..].copy_from_slice(&tag.as_ref()[..16]);
    p
}
/// The sender that a probe claims, to look up the key that must have signed it.
pub fn probe_sender(datagram: &[u8]) -> Option<u8> {
    (datagram.len() == PROBE_LENGTH && datagram[0] == PROBE).then(|| datagram[2])
}
pub fn read_probe(key: &hmac::Key, datagram: &[u8], me: u8) -> Option<Probe> {
    let from = probe_sender(datagram)?;
    let right = tag(key, datagram, me);
    // Both are 16 bytes. Compared in full, so that the time taken says nothing.
    let differs = right.as_ref()[..16]
        .iter()
        .zip(&datagram[12..])
        .fold(0, |d, (a, b)| d | (a ^ b));
    if differs != 0 || datagram[1] > PONG {
        return None;
    }
    Some(Probe {
        pong: datagram[1] == PONG,
        from,
        number: u64::from_be_bytes(datagram[4..12].try_into().ok()?),
    })
}

struct Direct {
    address: SocketAddr,
    heard: Instant,
    round_trip: Duration,
}

/// The ways to one member.
pub struct Path {
    candidates: Vec<SocketAddr>,
    asked: VecDeque<(u64, SocketAddr, Instant)>,
    number: u64,
    direct: Option<Direct>,
    next: Instant,
    eager_until: Instant,
}
impl Path {
    /// `number` should differ between runs, so that old answers do not count.
    pub fn new(number: u64, now: Instant) -> Self {
        Self {
            candidates: Vec::new(),
            asked: VecDeque::new(),
            number,
            direct: None,
            next: now,
            eager_until: now + EAGER_FOR,
        }
    }
    pub fn set_candidates(&mut self, candidates: &[SocketAddr], now: Instant) {
        let mut changed = false;
        for &address in candidates {
            changed |= self.add(address);
        }
        if changed {
            self.next = now;
            self.eager_until = now + EAGER_FOR;
        }
    }
    /// Also try an address. The newest ones are kept.
    pub fn add(&mut self, address: SocketAddr) -> bool {
        let useful = address.port() != 0
            && !address.ip().is_unspecified()
            && !address.ip().is_multicast()
            && member_of(address).is_none()
            && address.ip() != std::net::IpAddr::V4(Ipv4Addr::BROADCAST);
        if !useful || self.candidates.contains(&address) {
            return false;
        }
        if self.candidates.len() >= MOST_CANDIDATES + 2 {
            self.candidates.remove(0);
        }
        self.candidates.push(address);
        true
    }
    /// The way to send by, unless the host has to pass it on.
    pub fn direct(&self) -> Option<SocketAddr> {
        self.direct.as_ref().map(|d| d.address)
    }
    /// Where to send pings now, with the number to put in each.
    pub fn due(&mut self, now: Instant, mut ping: impl FnMut(SocketAddr, u64)) {
        if let Some(d) = &self.direct
            && now.saturating_duration_since(d.heard) >= DEAD
        {
            self.direct = None;
            self.next = now;
            self.eager_until = now + EAGER_FOR;
        }
        if now < self.next {
            return;
        }
        let one = self.direct();
        self.next = now
            + if one.is_some() {
                WATCH
            } else if now < self.eager_until {
                EAGER
            } else {
                PATIENT
            };
        let all = one.is_none().then_some(&self.candidates[..]);
        for &address in one.iter().chain(all.into_iter().flatten()) {
            self.number = self.number.wrapping_add(1);
            if self.asked.len() >= MOST_ASKED {
                self.asked.pop_front();
            }
            self.asked.push_back((self.number, address, now));
            ping(address, self.number);
        }
    }
    /// An answer to ping `number` came from `from`.
    pub fn answered(&mut self, number: u64, from: SocketAddr, now: Instant) {
        let Some(i) = self.asked.iter().position(|a| a.0 == number) else {
            return;
        };
        let Some((_, _, sent)) = self.asked.remove(i) else {
            return;
        };
        let round_trip = now.saturating_duration_since(sent);
        match &mut self.direct {
            Some(d) if d.address == from => {
                d.heard = now;
                d.round_trip = round_trip;
            }
            // Only for a much shorter way is a working one given up.
            Some(d) if round_trip >= d.round_trip / 2 => {}
            _ => {
                self.direct = Some(Direct {
                    address: from,
                    heard: now,
                    round_trip,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, &[n; 16])
    }

    #[test]
    fn only_the_right_key_and_receiver_accept_a_probe() {
        let probe = Probe {
            pong: true,
            from: 3,
            number: 9,
        };
        let bytes = write_probe(&key(1), &probe, 4);
        assert_eq!(read_probe(&key(1), &bytes, 4).map(|p| p.number), Some(9));
        assert!(read_probe(&key(2), &bytes, 4).is_none());
        assert!(read_probe(&key(1), &bytes, 5).is_none());
        for i in 0..bytes.len() {
            let mut changed = bytes;
            changed[i] ^= 4;
            assert!(i == 3 || read_probe(&key(1), &changed, 4).is_none(), "{i}");
        }
        assert!(read_probe(&key(1), &bytes[..27], 4).is_none());
    }

    #[test]
    fn an_answer_opens_the_way_and_silence_closes_it() {
        let mut now = Instant::now();
        let mut path = Path::new(100, now);
        let friend: SocketAddr = "192.0.2.1:5".parse().unwrap();
        path.set_candidates(&[friend, stand_in(1)], now);
        let mut asked = Vec::new();
        path.due(now, |to, n| asked.push((to, n)));
        assert_eq!(asked.len(), 1);
        path.answered(asked[0].1 + 1, friend, now);
        assert_eq!(path.direct(), None);
        path.answered(asked[0].1, friend, now);
        assert_eq!(path.direct(), Some(friend));
        for _ in 0..4 {
            now += WATCH;
            path.due(now, |_, _| {});
        }
        assert_eq!(path.direct(), Some(friend));
        now += WATCH;
        path.due(now, |_, _| {});
        assert_eq!(path.direct(), None);
    }
}
