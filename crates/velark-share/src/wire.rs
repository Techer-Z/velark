//! The messages of a session, and how its channels are set up.
use crate::MAX_PORTS;
use std::time::Duration;
use velark_native::ChannelConfig;

/// Credit, which goes against the data and so must not wait behind it.
pub const CONTROL: u8 = 0;
/// TCP flows are spread over channels 1 to `LANES`: a loss holds up one lane only, a new
/// flow does not wait behind a busy one, and the engine lets lanes take turns.
pub const LANES: u8 = 8;
pub const DATAGRAMS: u8 = LANES + 1;

/// Bytes of a flow that may be on the way or waiting to be written at the far end.
pub const WINDOW: usize = 512 * 1024;
/// Most bytes of a TCP flow in one message.
pub const CHUNK: usize = 32 * 1024;
/// Kind and flow before the bytes of a TCP message.
pub const HEADER: usize = 5;
/// Flow before a datagram.
pub const PREFIX: usize = 4;
/// A datagram that waited this long is of no use to a game, and is not sent or repaired.
const STALE: Duration = Duration::from_millis(100);

const OPEN: u8 = 1;
const DATA: u8 = 2;
const FIN: u8 = 3;
const RESET: u8 = 4;
const CREDIT: u8 = 5;

/// Which of the shared ports a flow goes to. It is part of the flow's number.
pub fn port_of(flow: u32) -> usize {
    flow as usize % MAX_PORTS
}

pub fn lane(flow: u32) -> u8 {
    1 + (flow / MAX_PORTS as u32 % u32::from(LANES)) as u8
}

pub fn channels() -> Vec<ChannelConfig> {
    let mut all = vec![ChannelConfig::reliable(CONTROL).priority(1)];
    all.extend((1..=LANES).map(|id| {
        ChannelConfig::reliable(id)
            .priority(2)
            .max_message(HEADER + CHUNK)
            .window(1024)
            .queue_bytes(1 << 20)
    }));
    all.push(
        ChannelConfig::unordered(DATAGRAMS)
            .priority(0)
            .max_message(PREFIX + 65_536)
            .queue_bytes(1 << 20)
            .max_age(STALE),
    );
    all
}

/// A message about a TCP flow.
#[derive(Debug, PartialEq, Eq)]
pub enum Tcp<'a> {
    /// The guest has a new connection. It names no target: there is only one.
    Open,
    Data(&'a [u8]),
    /// No more bytes come this way. The other way stays open.
    Fin,
    Reset,
    /// So many more bytes may be sent.
    Credit(u32),
}

/// The flow and what is said about it, or `None` for what no correct peer sends.
pub fn read(channel: u8, message: &[u8]) -> Option<(u32, Tcp<'_>)> {
    let (&[kind, a, b, c, d], rest) = message.split_first_chunk::<HEADER>()?;
    let flow = u32::from_be_bytes([a, b, c, d]);
    let on_lane = channel == lane(flow);
    let said = match kind {
        OPEN if on_lane && rest.is_empty() => Tcp::Open,
        DATA if on_lane && !rest.is_empty() && rest.len() <= CHUNK => Tcp::Data(rest),
        FIN if on_lane && rest.is_empty() => Tcp::Fin,
        RESET if on_lane && rest.is_empty() => Tcp::Reset,
        CREDIT if channel == CONTROL => Tcp::Credit(u32::from_be_bytes(rest.try_into().ok()?)),
        _ => return None,
    };
    Some((flow, said))
}

fn header(kind: u8, flow: u32) -> [u8; HEADER] {
    let [a, b, c, d] = flow.to_be_bytes();
    [kind, a, b, c, d]
}
pub fn open(flow: u32) -> [u8; HEADER] {
    header(OPEN, flow)
}
pub fn data(flow: u32) -> [u8; HEADER] {
    header(DATA, flow)
}
pub fn fin(flow: u32) -> [u8; HEADER] {
    header(FIN, flow)
}
pub fn reset(flow: u32) -> [u8; HEADER] {
    header(RESET, flow)
}
pub fn credit(flow: u32, bytes: u32) -> [u8; HEADER + 4] {
    let mut all = [0; HEADER + 4];
    all[..HEADER].copy_from_slice(&header(CREDIT, flow));
    all[HEADER..].copy_from_slice(&bytes.to_be_bytes());
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_messages_are_read() {
        assert_eq!(read(lane(9), &open(9)), Some((9, Tcp::Open)));
        assert_eq!(read(CONTROL, &credit(9, 7)), Some((9, Tcp::Credit(7))));
        let mut long = data(1).to_vec();
        long.resize(HEADER + CHUNK + 1, 0);
        for (channel, bad) in [
            // Another lane would not keep the order.
            (lane(13), &open(9)[..]),
            (CONTROL, &reset(0)),
            (lane(0), &credit(0, 1)),
            (CONTROL, &credit(0, 1)[..8]),
            (lane(1), &data(1)),
            (lane(1), &long),
            (lane(1), &[9, 0, 0, 0, 1]),
            (lane(1), &[1, 0, 0]),
            (lane(1), &[]),
        ] {
            assert_eq!(read(channel, bad), None, "{channel} {}", bad.len());
        }
        // Whatever comes, nothing panics.
        let mut state = 1u64;
        for _ in 0..100_000 {
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state
            };
            let bytes: Vec<u8> = (0..next() % 12).map(|_| (next() % 7) as u8).collect();
            read((next() % 11) as u8, &bytes);
        }
    }
}
