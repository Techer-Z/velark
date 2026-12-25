//! What the application gets to see.
use crate::{
    calls::Call,
    handle::{Handle, Room},
    jitter::Frame,
    part::{MemberId, PeerId, RoomId},
    pipes::PipeOffer,
    rooms::JoinRequest,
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
    /// Server only: someone wants to join a room.
    JoinRequest(JoinRequest),
    /// On a client, `MemberId::SERVER` marks what the server says itself.
    Message {
        room: Room,
        from: MemberId,
        body: Vec<u8>,
    },
    /// Also reported on a client for those who were there when it joined. `peer` is only
    /// known on the server.
    MemberJoined {
        room: Room,
        member: MemberId,
        peer: Option<PeerId>,
    },
    MemberLeft {
        room: Room,
        member: MemberId,
        peer: Option<PeerId>,
    },
    /// Client only: the server put us out of the room. The end of the session is not
    /// reported like this, `Disconnected` says it.
    Removed { room: Room, code: u8 },
    /// A value of a room changed. `None` means that the key was removed.
    State {
        room: Room,
        key: u32,
        value: Option<Vec<u8>>,
    },
    /// A peer asks for something. See `Call`.
    Call(Call),
    /// A peer wants to send bytes of any number. See `PipeOffer`.
    Pipe(PipeOffer),
    /// A member started a stream. Always comes before its first frame.
    StreamOpened {
        room: Room,
        from: MemberId,
        stream: StreamId,
        kind: StreamKind,
    },
    /// A frame to play or show now. Clients only.
    Stream {
        room: Room,
        from: MemberId,
        stream: StreamId,
        kind: StreamKind,
        frame: Frame,
    },
    StreamClosed {
        room: Room,
        from: MemberId,
        stream: StreamId,
    },
}
impl Event {
    /// The room that it is about.
    pub(crate) fn room(&self) -> Option<RoomId> {
        match self {
            Self::Message { room, .. }
            | Self::MemberJoined { room, .. }
            | Self::MemberLeft { room, .. }
            | Self::Removed { room, .. }
            | Self::State { room, .. }
            | Self::StreamOpened { room, .. }
            | Self::Stream { room, .. }
            | Self::StreamClosed { room, .. } => Some(room.id),
            Self::Connected { .. }
            | Self::Disconnected { .. }
            | Self::JoinRequest(_)
            | Self::Call(_)
            | Self::Pipe(_) => None,
        }
    }
    /// Bytes that it holds beside itself.
    pub(crate) fn payload(&self) -> usize {
        match self {
            Self::JoinRequest(ask) => 256 + ask.room().len() + ask.ticket().len(),
            Self::Message { body, .. } => body.len(),
            Self::State { value, .. } => value.as_ref().map_or(0, Vec::len),
            Self::Call(call) => 128 + call.body().len(),
            Self::Pipe(pipe) => 256 + pipe.label().len(),
            Self::Stream { frame, .. } => frame.data.len(),
            _ => 0,
        }
    }
    /// Parts know no handles. Give one to the events that the application can answer.
    pub(crate) fn attach(&mut self, handle: &Handle) {
        match self {
            Self::JoinRequest(ask) => ask.attach(handle),
            Self::Call(call) => call.attach(handle),
            Self::Pipe(pipe) => pipe.attach(handle),
            Self::Message { room, .. }
            | Self::MemberJoined { room, .. }
            | Self::MemberLeft { room, .. }
            | Self::Removed { room, .. }
            | Self::State { room, .. }
            | Self::StreamOpened { room, .. }
            | Self::Stream { room, .. }
            | Self::StreamClosed { room, .. } => room.handle = handle.clone(),
            _ => {}
        }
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
