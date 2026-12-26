//! Learning how a socket looks from outside: the binding request of STUN (RFC 5389) and the
//! address in its answer. No I/O: the caller sends from the socket that it asks about.
use std::net::SocketAddr;

/// Servers that answer to anybody, of different companies, since two have to agree. Asking
/// them tells them the address of this computer.
pub const SERVERS: [&str; 3] = [
    "stun.l.google.com:19302",
    "stun.cloudflare.com:3478",
    "stun.nextcloud.com:3478",
];
pub const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];

/// A binding request without attributes. `number` should be random: only the server
/// that was asked can then answer.
pub fn request(number: &[u8; 12]) -> Vec<u8> {
    let mut request = vec![0, 1, 0, 0];
    request.extend(COOKIE);
    request.extend(number);
    request
}

/// The IPv4 address in the answer to the request with `number`, whatever kind of address it
/// is. The caller checks that the answer came from the server.
pub fn answer(data: &[u8], number: &[u8; 12]) -> Option<SocketAddr> {
    let (head, mut rest) = data.split_first_chunk::<20>()?;
    let ours = head[..2] == [1, 1] && head[4..8] == COOKIE && head[8..] == *number;
    if !ours {
        return None;
    }
    let mut plain = None;
    while let Some(([a, b, c, d], after)) = rest.split_first_chunk::<4>() {
        let long = usize::from(u16::from_be_bytes([*c, *d]));
        let value = after.get(..long)?;
        // Family 1 is IPv4.
        if let [_, 1, p, q, w, x, y, z] = *value {
            match [*a, *b] {
                // Mixed with the cookie, since some routers rewrite addresses they see.
                [0, 0x20] => {
                    let mix = |v: [u8; 4]| std::array::from_fn(|i| v[i] ^ COOKIE[i]);
                    let ip: [u8; 4] = mix([w, x, y, z]);
                    let [p, q, ..]: [u8; 4] = mix([p, q, 0, 0]);
                    return Some(SocketAddr::from((ip, u16::from_be_bytes([p, q]))));
                }
                [0, 1] => {
                    let port = u16::from_be_bytes([p, q]);
                    plain = Some(SocketAddr::from(([w, x, y, z], port)));
                }
                _ => {}
            }
        }
        rest = after.get(long.next_multiple_of(4)..).unwrap_or_default();
    }
    plain
}
