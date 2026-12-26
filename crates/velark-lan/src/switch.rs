//! Where a packet goes, and whether it may. No I/O, and time comes as an argument.
use crate::packet::{self, ICMP, IGMP, Ipv4, TCP, UDP};
use std::{
    collections::{HashMap, HashSet},
    net::Ipv4Addr,
    time::Instant,
};

/// The most a packet may hold, so that it fits one datagram of 1200 bytes with its
/// encryption, which every path carries without cutting it into pieces.
pub const MTU: usize = 1120;
const MSS: u16 = (MTU - 40) as u16;

/// Ports on which Windows and others offer what nobody should get at by surprise: file and
/// printer sharing, remote procedure calls, remote desktop and control, SSH.
pub const GUARDED_TCP: [u16; 9] = [22, 135, 139, 445, 593, 3389, 5900, 5985, 5986];
pub const GUARDED_UDP: [u16; 4] = [135, 137, 138, 3389];

/// Broadcasts and multicasts per second that one member may send, and at once.
const FLOODS: f64 = 100.0;
const FLOOD_BURST: f64 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    Tcp,
    Udp,
}

/// Why a packet was not passed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drop {
    /// Not a whole IPv4 packet, too long, or one that names its own way.
    Malformed,
    /// From an address that is not its sender's.
    Spoofed,
    /// To an address that is none of ours to deliver.
    Elsewhere,
    Firewall,
    Flood,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outbound {
    One(u16),
    All,
}

/// A supply that refills at a steady rate.
#[derive(Debug)]
struct Bucket {
    left: f64,
    since: Instant,
}
impl Bucket {
    fn new(now: Instant) -> Self {
        Self {
            left: FLOOD_BURST,
            since: now,
        }
    }
    fn take(&mut self, now: Instant) -> bool {
        let passed = now.saturating_duration_since(self.since).as_secs_f64();
        self.since = now.max(self.since);
        self.left = (self.left + passed * FLOODS).min(FLOOD_BURST);
        let enough = self.left >= 1.0;
        if enough {
            self.left -= 1.0;
        }
        enough
    }
}

/// The table of one member: who has which address, and what may come in.
#[derive(Debug)]
pub struct Switch {
    me: Ipv4Addr,
    members: HashMap<Ipv4Addr, u16>,
    sources: HashMap<u16, (Ipv4Addr, Bucket)>,
    own: Bucket,
    allowed: HashSet<(Protocol, u16)>,
}
impl Switch {
    /// `me` is in the /24 that all members share.
    pub fn new(me: Ipv4Addr, now: Instant) -> Self {
        Self {
            me,
            members: HashMap::new(),
            sources: HashMap::new(),
            own: Bucket::new(now),
            allowed: HashSet::new(),
        }
    }
    pub fn set_member(&mut self, id: u16, address: Ipv4Addr, now: Instant) {
        self.remove_member(id);
        if address != self.me {
            self.members.insert(address, id);
            self.sources.insert(id, (address, Bucket::new(now)));
        }
    }
    pub fn remove_member(&mut self, id: u16) {
        if let Some((address, _)) = self.sources.remove(&id) {
            self.members.remove(&address);
        }
    }
    /// Let others reach a port that is guarded by default.
    pub fn allow_port(&mut self, protocol: Protocol, port: u16) {
        self.allowed.insert((protocol, port));
    }
    pub fn guard_port(&mut self, protocol: Protocol, port: u16) {
        self.allowed.remove(&(protocol, port));
    }

    /// Broadcast of the subnet or of everywhere, or multicast.
    fn for_everyone(&self, to: Ipv4Addr) -> bool {
        let [a, b, c, _] = self.me.octets();
        to.is_broadcast() || to == Ipv4Addr::new(a, b, c, 255) || to.is_multicast()
    }

    /// A packet that the system wants to send.
    pub fn outbound(&mut self, packet: &mut [u8], now: Instant) -> Result<Outbound, Drop> {
        let ip = read(packet)?;
        if ip.source != self.me {
            return Err(Drop::Spoofed);
        }
        let to = if self.for_everyone(ip.destination) {
            if !self.own.take(now) {
                return Err(Drop::Flood);
            }
            Outbound::All
        } else {
            let id = self.members.get(&ip.destination).ok_or(Drop::Elsewhere)?;
            Outbound::One(*id)
        };
        packet::clamp_mss(packet, &ip, MSS);
        Ok(to)
    }

    /// A packet that member `from` sent. `Ok` means it may be handed to the system.
    pub fn inbound(&mut self, from: u16, packet: &mut [u8], now: Instant) -> Result<(), Drop> {
        let ip = read(packet)?;
        let everyone = self.for_everyone(ip.destination);
        let (address, bucket) = self.sources.get_mut(&from).ok_or(Drop::Spoofed)?;
        if ip.source != *address {
            return Err(Drop::Spoofed);
        }
        if everyone {
            if !bucket.take(now) {
                return Err(Drop::Flood);
            }
        } else if ip.destination != self.me {
            return Err(Drop::Elsewhere);
        }
        // Later fragments are of no use without the first, which is checked.
        if ip.offset == 0 {
            self.guard(&ip, packet)?;
        }
        packet::clamp_mss(packet, &ip, MSS);
        Ok(())
    }

    fn guard(&self, ip: &Ipv4, packet: &[u8]) -> Result<(), Drop> {
        let (protocol, guarded) = match ip.protocol {
            TCP => (Protocol::Tcp, &GUARDED_TCP[..]),
            UDP => (Protocol::Udp, &GUARDED_UDP[..]),
            ICMP | IGMP => return Ok(()),
            // Such as a tunnel, inside of which nobody would see a guarded port.
            _ => return Err(Drop::Firewall),
        };
        // A first fragment too short to name its port would slip past.
        let port = ip.destination_port(packet).ok_or(Drop::Malformed)?;
        if guarded.contains(&port) && !self.allowed.contains(&(protocol, port)) {
            return Err(Drop::Firewall);
        }
        Ok(())
    }
}

fn read(packet: &[u8]) -> Result<Ipv4, Drop> {
    Ipv4::parse(packet)
        .filter(|ip| packet.len() <= MTU && !ip.source_routed)
        .ok_or(Drop::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ME: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 1);
    const BEA: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 2);
    const CAL: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 3);

    fn switch() -> (Switch, Instant) {
        let now = Instant::now();
        let mut s = Switch::new(ME, now);
        s.set_member(1, BEA, now);
        s.set_member(2, CAL, now);
        (s, now)
    }
    fn udp(from: Ipv4Addr, to: Ipv4Addr, port: u16) -> Vec<u8> {
        let mut payload = [0; 8];
        payload[2..4].copy_from_slice(&port.to_be_bytes());
        packet::build(from, to, UDP, &payload)
    }

    #[test]
    fn unicast_goes_to_its_member_and_broadcast_to_all() {
        let (mut s, now) = switch();
        assert_eq!(s.outbound(&mut udp(ME, CAL, 7), now), Ok(Outbound::One(2)));
        for to in [[255; 4], [10, 7, 0, 255], [224, 0, 0, 251]] {
            let mut p = udp(ME, to.into(), 7);
            assert_eq!(s.outbound(&mut p, now), Ok(Outbound::All));
        }
        for to in [[8, 8, 8, 8], [10, 7, 0, 9], [10, 7, 1, 2]] {
            let mut p = udp(ME, to.into(), 7);
            assert_eq!(s.outbound(&mut p, now), Err(Drop::Elsewhere));
        }
    }

    #[test]
    fn nobody_speaks_for_another() {
        let (mut s, now) = switch();
        assert_eq!(s.inbound(1, &mut udp(CAL, ME, 7), now), Err(Drop::Spoofed));
        assert_eq!(s.inbound(1, &mut udp(ME, ME, 7), now), Err(Drop::Spoofed));
        assert_eq!(s.inbound(9, &mut udp(BEA, ME, 7), now), Err(Drop::Spoofed));
        assert_eq!(s.outbound(&mut udp(CAL, BEA, 7), now), Err(Drop::Spoofed));
        assert_eq!(s.inbound(1, &mut udp(BEA, ME, 7), now), Ok(()));
        // Nor does a member get to send to others through us.
        assert_eq!(
            s.inbound(1, &mut udp(BEA, CAL, 7), now),
            Err(Drop::Elsewhere)
        );
        s.remove_member(1);
        assert_eq!(s.inbound(1, &mut udp(BEA, ME, 7), now), Err(Drop::Spoofed));
    }

    #[test]
    fn dangerous_ports_stay_shut_until_opened() {
        let (mut s, now) = switch();
        assert_eq!(
            s.inbound(1, &mut udp(BEA, ME, 137), now),
            Err(Drop::Firewall)
        );
        s.allow_port(Protocol::Udp, 137);
        assert_eq!(s.inbound(1, &mut udp(BEA, ME, 137), now), Ok(()));
        s.guard_port(Protocol::Udp, 137);
        assert_eq!(
            s.inbound(1, &mut udp(BEA, ME, 137), now),
            Err(Drop::Firewall)
        );
        let mut smb = packet::build(BEA, ME, TCP, &[0x80, 0, 1, 0xbd]);
        assert_eq!(s.inbound(1, &mut smb, now), Err(Drop::Firewall));
        // 4 and 41 carry whole packets inside, 47 can.
        for protocol in [4, 41, 47] {
            let mut tunnel = packet::build(BEA, ME, protocol, &[0x80, 0, 0, 7]);
            assert_eq!(s.inbound(1, &mut tunnel, now), Err(Drop::Firewall));
        }
        let mut ping = packet::build(BEA, ME, ICMP, &[8, 0, 0, 0]);
        assert_eq!(s.inbound(1, &mut ping, now), Ok(()));
        let mut tiny = packet::build(BEA, ME, TCP, &[0x80, 0]);
        assert_eq!(s.inbound(1, &mut tiny, now), Err(Drop::Malformed));
    }

    #[test]
    fn floods_are_held_back_and_recover() {
        let (mut s, now) = switch();
        let all = Ipv4Addr::BROADCAST;
        let sent = (0..1000)
            .filter(|_| s.inbound(1, &mut udp(BEA, all, 7), now).is_ok())
            .count();
        assert_eq!(sent, FLOOD_BURST as usize);
        // Another member has a supply of its own.
        assert_eq!(s.inbound(2, &mut udp(CAL, all, 7), now), Ok(()));
        let later = now + Duration::from_secs(1);
        assert_eq!(s.inbound(1, &mut udp(BEA, all, 7), later), Ok(()));
    }
}
