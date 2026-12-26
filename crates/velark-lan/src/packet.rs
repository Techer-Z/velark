//! Just enough IPv4 to decide where a packet may go. Every reader is total.
use std::net::Ipv4Addr;

pub const ICMP: u8 = 1;
pub const IGMP: u8 = 2;
pub const TCP: u8 = 6;
pub const UDP: u8 = 17;

/// The parts of an IPv4 header that decisions are made on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv4 {
    pub source: Ipv4Addr,
    pub destination: Ipv4Addr,
    pub protocol: u8,
    /// Where the transport header starts.
    pub header: usize,
    /// Position in the datagram this is a fragment of, in bytes. Zero if whole or first.
    pub offset: usize,
    pub source_routed: bool,
}
impl Ipv4 {
    /// `None` unless the lengths in the header agree with the packet.
    pub fn parse(packet: &[u8]) -> Option<Self> {
        let first = *packet.first()?;
        let header = usize::from(first & 0x0f) * 4;
        if first >> 4 != 4 || header < 20 || packet.len() < header {
            return None;
        }
        if usize::from(u16::from_be_bytes([packet[2], packet[3]])) != packet.len() {
            return None;
        }
        let address =
            |at: usize| Ipv4Addr::new(packet[at], packet[at + 1], packet[at + 2], packet[at + 3]);
        Some(Self {
            source: address(12),
            destination: address(16),
            protocol: packet[9],
            header,
            offset: usize::from(u16::from_be_bytes([packet[6], packet[7]]) & 0x1fff) * 8,
            source_routed: source_routed(&packet[20..header]),
        })
    }
    /// The port a TCP or UDP packet goes to. Only the first fragment names it.
    pub fn destination_port(&self, packet: &[u8]) -> Option<u16> {
        let at = self.header + 2;
        let bytes = packet.get(at..at + 2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    }
}

/// Whether the options name a way the packet shall take.
fn source_routed(mut options: &[u8]) -> bool {
    while let Some(&kind) = options.first() {
        match kind {
            0 => return false,
            1 => options = &options[1..],
            131 | 137 => return true,
            _ => {
                let length = options.get(1).map_or(0, |&l| usize::from(l));
                if length < 2 || length > options.len() {
                    return false;
                }
                options = &options[length..];
            }
        }
    }
    false
}

/// The Internet checksum of `data`, added to `sum`.
fn add(mut sum: u32, data: &[u8]) -> u32 {
    let (pairs, rest) = data.as_chunks::<2>();
    for &pair in pairs {
        sum += u32::from(u16::from_be_bytes(pair));
    }
    if let [last] = rest {
        sum += u32::from(*last) << 8;
    }
    sum
}
fn fold(mut sum: u32) -> u16 {
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}
/// The checksum to put where `data` has zeros for it.
pub fn checksum(data: &[u8]) -> u16 {
    fold(add(0, data))
}

/// Lower the segment size that a TCP connection asks for in its first packets to what fits
/// through the tunnel. Returns whether the packet was changed.
pub fn clamp_mss(packet: &mut [u8], ip: &Ipv4, most: u16) -> bool {
    const SYN: u8 = 2;
    if ip.protocol != TCP || ip.offset != 0 {
        return false;
    }
    let Some(tcp) = packet.get_mut(ip.header..) else {
        return false;
    };
    if tcp.len() < 20 || tcp[13] & SYN == 0 {
        return false;
    }
    let end = usize::from(tcp[12] >> 4) * 4;
    if end < 20 || end > tcp.len() {
        return false;
    }
    let mut at = 20;
    while at < end {
        match tcp[at] {
            0 => break,
            1 => at += 1,
            kind => {
                let length = tcp.get(at + 1).map_or(0, |&l| usize::from(l));
                if length < 2 || at + length > end {
                    break;
                }
                if kind == 2 && length == 4 {
                    let old = u16::from_be_bytes([tcp[at + 2], tcp[at + 3]]);
                    if old <= most {
                        return false;
                    }
                    // RFC 1624: adjust the checksum rather than sum the segment again. The
                    // value may start at an odd place, where its bytes count swapped.
                    let swap = |v: u16| if at % 2 == 0 { v } else { v.swap_bytes() };
                    let check = u16::from_be_bytes([tcp[16], tcp[17]]);
                    let sum = u32::from(!check) + u32::from(!swap(old)) + u32::from(swap(most));
                    tcp[at + 2..at + 4].copy_from_slice(&most.to_be_bytes());
                    tcp[16..18].copy_from_slice(&fold(sum).to_be_bytes());
                    return true;
                }
                at += length;
            }
        }
    }
    false
}

/// An IPv4 packet around `payload`, for tests and the benchmark.
pub fn build(source: Ipv4Addr, destination: Ipv4Addr, protocol: u8, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 20];
    p[0] = 0x45;
    let total = (20 + payload.len()).min(0xffff) as u16;
    p[2..4].copy_from_slice(&total.to_be_bytes());
    p[8] = 64;
    p[9] = protocol;
    p[12..16].copy_from_slice(&source.octets());
    p[16..20].copy_from_slice(&destination.octets());
    let sum = checksum(&p);
    p[10..12].copy_from_slice(&sum.to_be_bytes());
    p.extend_from_slice(&payload[..usize::from(total) - 20]);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Ipv4Addr = Ipv4Addr::new(10, 1, 2, 1);
    const B: Ipv4Addr = Ipv4Addr::new(10, 1, 2, 2);

    #[test]
    fn reads_what_it_builds_and_nothing_cut_short() {
        let p = build(A, B, UDP, &[0, 9, 0, 53, 0, 8, 0, 0]);
        let ip = Ipv4::parse(&p).unwrap();
        assert_eq!((ip.source, ip.destination, ip.protocol), (A, B, UDP));
        assert_eq!(ip.destination_port(&p), Some(53));
        assert_eq!(checksum(&p[..20]), 0);
        for end in 0..p.len() {
            assert_eq!(Ipv4::parse(&p[..end]), None);
        }
    }

    #[test]
    fn no_bytes_make_it_panic() {
        let mut state = 1u64;
        let mut p = [0; 100];
        for _ in 0..20_000 {
            for byte in &mut p {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                *byte = (state >> 56) as u8;
            }
            // Past the first checks more often than chance would.
            p[0] = 0x40 | (p[0] & 0x0f);
            let length = 20 + usize::from(p[1] % 80);
            p[2..4].copy_from_slice(&(length as u16).to_be_bytes());
            if let Some(ip) = Ipv4::parse(&p[..length]) {
                ip.destination_port(&p[..length]);
                clamp_mss(&mut p[..length], &ip, 500);
            }
        }
    }

    /// A SYN with an MSS of 1460 behind `before` no-ops, with a correct checksum.
    fn syn(before: usize) -> Vec<u8> {
        let mut tcp = vec![0; 20];
        tcp[13] = 2;
        tcp.extend(vec![1; before]);
        tcp.extend([2, 4, 0x05, 0xb4]);
        while tcp.len() % 4 != 0 {
            tcp.push(0);
        }
        tcp[12] = (tcp.len() as u8 / 4) << 4;
        let sum = whole(&tcp);
        tcp[16..18].copy_from_slice(&sum.to_be_bytes());
        build(A, B, TCP, &tcp)
    }
    fn whole(tcp: &[u8]) -> u16 {
        let mut pseudo = [A.octets(), B.octets()].concat();
        pseudo.extend([0, TCP]);
        pseudo.extend((tcp.len() as u16).to_be_bytes());
        pseudo.extend(tcp);
        checksum(&pseudo)
    }

    #[test]
    fn the_segment_size_shrinks_and_the_checksum_stays_right() {
        for before in 0..3 {
            let mut p = syn(before);
            let ip = Ipv4::parse(&p).unwrap();
            assert!(clamp_mss(&mut p, &ip, 1080));
            assert_eq!(&p[42 + before..44 + before], &1080u16.to_be_bytes());
            assert_eq!(whole(&p[20..]), 0, "options at {before}");
            assert!(!clamp_mss(&mut p, &ip, 1080));
        }
    }
}
