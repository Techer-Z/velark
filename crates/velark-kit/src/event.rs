//! What the application gets to see.
use crate::{
    handle::Handle,
    jitter::Frame,
    part::{MemberId, PeerId, RoomId},
    streams::{StreamId, StreamKind},
};
use velark_native::{CloseReason, PublicKey};

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// A peer proved that it owns `key` and speaks a version that we understand.
    Connected { peer: PeerId, key: PublicKey },
    /// The last event about this peer.
    Disconnected { peer: PeerId, reason: Reason },
    // ---- rooms ----
    // ---- state ----
    // ---- calls ----
    // ---- streams ----
    /// A member started a stream. Always comes before its first frame.
    StreamOpened {
        room: RoomId,
        from: MemberId,
        stream: StreamId,
        kind: StreamKind,
    },
    /// A frame to play or show now. Clients only.
    Stream {
        room: RoomId,
        from: MemberId,
        stream: StreamId,
        kind: StreamKind,
        frame: Frame,
    },
    StreamClosed {
        room: RoomId,
        from: MemberId,
        stream: StreamId,
    },
}
impl Event {
    /// Parts know no handles. Give one to the events that the application can answer.
    pub(crate) fn attach(&mut self, _handle: &Handle) {
        // ---- rooms ----
        // ---- calls ----
    }
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reason {
    /// This side ended it.
    Local,
    /// The application on the other side ended it with this code.
    Remote(u8),
    /// Nothing arrived for too long.
    Lost,
    /// The two sides have no version in common.
    Version,
    /// One side broke the protocol, or did not say hello in time.
    Violation,
    /// More had to be sent than the peer took.
    Slow,
    /// A newer session of the same key took its place.
    Replaced,
}
/// The codes that the kit itself closes with. Those of the application are below 256.
const VERSION: u16 = 0xff01;
const VIOLATION: u16 = 0xff02;
const SLOW: u16 = 0xff03;

impl Reason {
    /// What to tell the peer.
    pub(crate) fn code(self) -> u16 {
        match self {
            Self::Version => VERSION,
            Self::Violation => VIOLATION,
            Self::Slow => SLOW,
            Self::Remote(code) => code.into(),
            Self::Local | Self::Lost | Self::Replaced => 0,
        }
    }
    pub(crate) fn from_engine(reason: CloseReason) -> Self {
        match reason {
            CloseReason::Local => Self::Local,
            CloseReason::Peer(VERSION) => Self::Version,
            CloseReason::Peer(SLOW) => Self::Slow,
            CloseReason::Peer(code) => u8::try_from(code).map_or(Self::Violation, Self::Remote),
            CloseReason::Idle | CloseReason::HandshakeTimeout => Self::Lost,
            CloseReason::Protocol => Self::Violation,
            CloseReason::Superseded => Self::Replaced,
        }
    }
}
