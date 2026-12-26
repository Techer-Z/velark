//! Share one local service: the host names a TCP and/or UDP port of its own computer, and a
//! friend with an invite reaches that port, and nothing else, through a loopback address.
//! See the README for what works and what does not.
#![forbid(unsafe_code)]

mod guest;
mod host;
pub mod invite;
mod mux;
pub mod presets;
pub mod store;
mod wire;

pub use guest::{Guest, JoinConfig};
pub use host::{Host, HostConfig};
pub use invite::Invite;
pub use presets::{PRESETS, Preset};
pub use store::{Named, Store};
pub use velark_native::{Identity, PublicKey};

use std::{io, net::SocketAddr, time::Duration};

/// Ports of each protocol that one share holds.
pub const MAX_PORTS: usize = 4;
/// TCP connections of one guest at a time.
pub const MAX_TCP_FLOWS: usize = 64;
/// UDP source addresses of one guest at a time.
pub const MAX_UDP_FLOWS: usize = 64;
/// Guests of one host at a time.
pub const MAX_GUESTS: usize = 8;

/// Close codes of a session.
const BYE: u16 = 0;
const REMOVED: u16 = 1;
const STOPPED: u16 = 2;
const BROKEN: u16 = 3;

/// Events that may wait for the application. Later ones are dropped.
const EVENTS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// Host: a guest came in, with the invite of this key.
    Joined {
        guest: u32,
        addr: SocketAddr,
        invite: PublicKey,
    },
    /// Host: a guest left, was removed or broke the protocol. Its flows are closed.
    Left { guest: u32 },
    /// Guest: the host was reached again.
    Connected { addr: SocketAddr },
    /// Guest: the session ended. All flows are closed, and it is tried again.
    Disconnected,
    /// Guest: the host removed us. Nothing more happens.
    Removed,
}

/// One TCP connection or UDP source address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlowStats {
    pub guest: u32,
    pub flow: u32,
    pub tcp: bool,
    /// Bytes from the local program into the tunnel.
    pub sent: u64,
    /// Bytes from the tunnel to the local program.
    pub received: u64,
}

/// The path to one peer, as the engine sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathStats {
    pub guest: u32,
    /// The key of their invite. For a guest, the key of the host.
    pub invite: [u8; 32],
    /// Round trip through the tunnel: what the share adds to the service, both ways.
    pub rtt: Option<Duration>,
    /// Recent packets lost out of a million. Most are repaired.
    pub loss_ppm: u32,
    pub packets_lost: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub paths: Vec<PathStats>,
    /// Open flows.
    pub flows: Vec<FlowStats>,
    /// All bytes, also of flows that are gone.
    pub sent: u64,
    pub received: u64,
    /// UDP datagrams that this side gave up on: no room, no flow left, or a socket error.
    pub dropped: u64,
}

#[cfg(test)]
mod hostile;

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the share has stopped")
}
