//! Voice and video frames that arrive in time or not at all, see "Streams" in
//! `docs/framework.md`.
//!
//! A client opens and closes streams on the messages channel and sends frames on the voice
//! or video channel. The server relays them, stamping the member id of the sender.
//!
//! Opens and closes share the channel of joins and leaves, both ways, so none of them
//! overtakes the membership that it belongs to. Channels do not wait for each other, so a
//! frame may still come before the open of its stream, or long before its close.
use crate::{
    event::Event,
    handle::{Handle, Room},
    hello::{Agreed, DATA, Limits},
    jitter::{Frame, Jitter, newer},
    part::{MemberId, Membership, Out, Part, PeerId, Role, RoomId, Violation},
    wire::{Channel, Reader},
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

// From a client.
const OPEN: u8 = 0x40;
const CLOSE: u8 = 0x41;
const VOICE: u8 = 0x42;
const VIDEO: u8 = 0x43;
/// Only with a peer that has `DATA`, as `HEARD_DATA` and all else about such a stream.
const QUICK: u8 = 0x46;
// From the server. Kinds of their own, so that neither can pass for the other.
const OPENED: u8 = 0x48;
const CLOSED: u8 = 0x49;
const HEARD_VOICE: u8 = 0x4a;
const HEARD_VIDEO: u8 = 0x4b;
const HEARD_DATA: u8 = 0x4f;

/// Kind, room, member, stream, number and capture time of a relayed frame.
const HEADER: usize = 1 + 2 + 4 + 2 + 4 + 8;
/// What fits the voice and video channels once the server has added its header.
const MAX_VOICE: usize = 2 * 1024 - HEADER;
const MAX_VIDEO: usize = 256 * 1024 - HEADER;
const MAX_DATA: usize = 16 * 1024 - HEADER;

/// Every open is passed on to a whole room on a reliable channel, so they are rationed. A
/// client holds itself to the stricter rate, and delay on the way cannot push it past the
/// other one.
const CLIENT_OPENS: Ration = Ration {
    burst: 16,
    every: Duration::from_secs(1),
};
const SERVER_OPENS: Ration = Ration {
    burst: 48,
    every: Duration::from_millis(500),
};
/// Channels do not wait for each other, so the last frames can arrive after the close. A
/// closed stream takes them for this long: longer than either channel keeps trying.
const LINGER: Duration = Duration::from_millis(250);
/// What the server relays of one client, over all its streams, because every frame costs a
/// copy for each listener. Frames beyond it are dropped. 1000 frames a second, which is ten
/// voices at 100 each, and as many at once after an outage.
const FRAMES: Ration = Ration {
    burst: 1000,
    every: Duration::from_millis(1),
};
/// Bytes of relayed messages: 8 MB a second (64 Mbit/s), and 4 MB at once.
const BYTES: Ration = Ration {
    burst: 4_000_000,
    every: Duration::from_nanos(125),
};
/// Closed streams that a client remembers, so that late frames do not revive them.
const REMEMBERED: usize = 256;
/// Members that one route can name.
const MAX_LISTENERS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    /// Frames of at most 2027 bytes, played through a jitter buffer.
    Voice,
    /// Frames of at most 256 KiB less 21 bytes. The newest wins and nothing waits.
    Video,
    /// Anything else that is only of use at once, in pieces of at most 16 KiB less 21 bytes:
    /// positions, pointers, input, sensors. Every piece that arrives is handed over at once
    /// and once, also after a later one. `Frame::number` tells the order.
    Data,
}
impl StreamKind {
    fn max_frame(self) -> usize {
        match self {
            Self::Voice => MAX_VOICE,
            Self::Video => MAX_VIDEO,
            Self::Data => MAX_DATA,
        }
    }
    fn byte(self) -> u8 {
        match self {
            Self::Voice => 0,
            Self::Video => 1,
            Self::Data => 2,
        }
    }
    fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Voice),
            1 => Some(Self::Video),
            2 => Some(Self::Data),
            _ => None,
        }
    }
    fn channel(self) -> Channel {
        match self {
            Self::Voice => Channel::Voice,
            Self::Video => Channel::Video,
            Self::Data => Channel::Data,
        }
    }
}

/// Names one stream of a member. The member does not use it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StreamId(pub(crate) u16);

/// Who hears a member. Nobody hears themselves, whatever the route says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Everyone,
    /// Only these members. An empty list means nobody.
    Only(Vec<MemberId>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamError {
    /// This client is not in the room, or this is a server.
    NotInRoom,
    /// The server has a version that does not know this kind.
    Unsupported,
    /// As many streams are open as `Limits::streams` allows.
    TooMany,
    /// Streams were opened too often. Try again in a second.
    TooFast,
    /// The frame is larger than its kind allows.
    TooLarge,
    /// The node has too much to do. The frame is dropped.
    Busy,
    /// The stream, the room, the session or the node is gone.
    Closed,
}
impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}
impl std::error::Error for StreamError {}

/// Set once a stream is over, by whoever ends it.
type Over = Arc<AtomicBool>;

/// A stream of this client. Dropping it closes it.
#[derive(Debug)]
pub struct Stream {
    id: StreamId,
    kind: StreamKind,
    over: Over,
    next: AtomicU32,
    handle: Handle,
}
impl Stream {
    pub fn id(&self) -> StreamId {
        self.id
    }
    pub fn kind(&self) -> StreamKind {
        self.kind
    }
    /// Send one encoded unit that was captured at `captured_at` of your own clock. Never
    /// waits: if the node is busy the frame is dropped.
    pub fn push(&self, captured_at: Duration, data: &[u8]) -> Result<(), StreamError> {
        if self.over.load(Relaxed) {
            return Err(StreamError::Closed);
        }
        if data.len() > self.kind.max_frame() {
            return Err(StreamError::TooLarge);
        }
        // A dropped frame keeps its number, so that receivers see the gap.
        let number = self.next.fetch_add(1, Relaxed);
        let micros = u64::try_from(captured_at.as_micros()).unwrap_or(u64::MAX);
        let (id, over, data) = (self.id, self.over.clone(), data.to_vec());
        self.handle
            .try_with(move |parts, _, out| {
                parts.streams.send(id, &over, number, micros, &data, out);
            })
            .map_err(|gone| match gone {
                true => StreamError::Closed,
                false => StreamError::Busy,
            })
    }
    /// The same as dropping it.
    pub fn close(self) {}
}
impl Drop for Stream {
    fn drop(&mut self) {
        let (id, over) = (self.id, self.over.clone());
        // Queued behind the frames pushed before, so that they still go out.
        let asked = self
            .handle
            .try_with(move |parts, _, out| parts.streams.close(id, &over, out));
        if asked.is_err() {
            // The queue is full, so the task is busy and will look at this in `tick`.
            self.over.store(true, Relaxed);
        }
    }
}

impl Room {
    /// Start talking or showing in this room. Clients only.
    pub async fn open_stream(&self, kind: StreamKind) -> Result<Stream, StreamError> {
        let (room, era) = (self.id, self.handle.era());
        let handle = self.handle.clone();
        // Made in the task of the node: if this call is given up, the stream is dropped
        // unread, which closes it.
        let opened = self
            .handle
            .with(move |parts, now, out| {
                if parts.rooms.stale(room, era) {
                    return Err(StreamError::Closed);
                }
                let (id, over) = parts.streams.open(now, room, kind, out)?;
                Ok(Stream {
                    id,
                    kind,
                    over,
                    next: AtomicU32::new(0),
                    handle,
                })
            })
            .await;
        opened.map_err(|_| StreamError::Closed)?
    }
    /// Choose who hears all streams of a member, also those it opens later. Servers only.
    /// Forgotten when the member leaves.
    pub async fn route(&self, member: MemberId, route: Route) -> Result<(), StreamError> {
        self.set_route(member, None, route).await
    }
    /// Choose who hears one stream, instead of what `route` says about its member. Ignored
    /// until `Event::StreamOpened` has told of the stream.
    pub async fn route_stream(
        &self,
        member: MemberId,
        stream: StreamId,
        route: Route,
    ) -> Result<(), StreamError> {
        self.set_route(member, Some(stream), route).await
    }
    async fn set_route(
        &self,
        member: MemberId,
        stream: Option<StreamId>,
        route: Route,
    ) -> Result<(), StreamError> {
        let (room, era) = (self.id, self.handle.era());
        let done = self.handle.with(move |parts, _, _| {
            if parts.rooms.stale(room, era) {
                return Err(StreamError::Closed);
            }
            parts.streams.route(room, member, stream, route);
            Ok(())
        });
        done.await.map_err(|_| StreamError::Closed)?
    }
}

struct Ration {
    burst: u32,
    every: Duration,
}
impl Ration {
    /// `spent` is the time until which the past has used up the ration.
    fn take(&self, spent: &mut Option<Instant>, now: Instant) -> bool {
        let after = self.after(*spent, now, 1);
        *spent = after.or(*spent);
        after.is_some()
    }
    /// What `spent` becomes with so many more, if the ration has room for them.
    fn after(&self, spent: Option<Instant>, now: Instant, units: u32) -> Option<Instant> {
        let to = spent.map_or(now, |s| s.max(now)) + self.every * units;
        (to - now <= self.every * self.burst).then_some(to)
    }
}

/// Listeners as a set, for a quick look on every frame. `None` means everyone.
type Listeners = Option<BTreeSet<MemberId>>;
fn listeners(route: Route) -> Listeners {
    match route {
        Route::Everyone => None,
        Route::Only(members) => Some(members.into_iter().take(MAX_LISTENERS).collect()),
    }
}

// ---- server ----

struct Member {
    peer: PeerId,
    heard_by: Listeners,
}

/// A stream of a client, as the server knows it.
struct Source {
    room: RoomId,
    member: MemberId,
    kind: StreamKind,
    heard_by: Option<Listeners>,
    /// Opened too often. Nobody hears of it.
    muted: bool,
    /// Closed, and relayed until then.
    closing: Option<Instant>,
}
impl Source {
    fn over(&self, now: Instant) -> bool {
        self.closing.is_some_and(|end| end <= now)
    }
}

#[derive(Default)]
struct Speaker {
    sources: BTreeMap<u16, Source>,
    /// The highest id that an open has named. Opens arrive in order, so a frame of a lower
    /// id without a source belongs to a closed stream.
    opened: u16,
    spent: Option<Instant>,
    frames: Option<Instant>,
    bytes: Option<Instant>,
}
impl Speaker {
    fn live(&self) -> impl Iterator<Item = (&u16, &Source)> {
        self.sources.iter().filter(|(_, s)| s.closing.is_none())
    }
    /// Take one frame of so many bytes off both rations, or neither.
    fn afford(&mut self, now: Instant, size: usize) -> bool {
        let size = u32::try_from(size).unwrap_or(u32::MAX);
        let frames = FRAMES.after(self.frames, now, 1);
        let bytes = BYTES.after(self.bytes, now, size);
        let (Some(frames), Some(bytes)) = (frames, bytes) else {
            return false;
        };
        (self.frames, self.bytes) = (Some(frames), Some(bytes));
        true
    }
}

// ---- client ----

struct Local {
    room: RoomId,
    kind: StreamKind,
    over: Over,
}

/// Room, member and stream of somebody else.
type Key = (RoomId, MemberId, u16);

struct Incoming {
    /// What events name the room by.
    room: Room,
    kind: StreamKind,
    voice: Jitter,
    /// The number of the newest video frame.
    newest: Option<u32>,
    heard: Instant,
    /// Closed by the sender: takes late frames until then, and plays out what arrived.
    closing: Option<Instant>,
}

pub(crate) struct Streams {
    role: Role,
    /// Streams that one client may have open.
    most: usize,
    /// Streams of others that a client keeps.
    most_incoming: usize,

    // Server.
    members: BTreeMap<(RoomId, MemberId), Member>,
    seats: BTreeMap<(PeerId, RoomId), MemberId>,
    speakers: BTreeMap<PeerId, Speaker>,
    /// Closed streams by when they end.
    lingering: BTreeSet<(Instant, PeerId, u16)>,
    /// Peers that know streams of data. Nobody else is told of one.
    quick: BTreeSet<PeerId>,

    // Client.
    /// The server and the `era` of each room that we are in.
    rooms: BTreeMap<RoomId, (PeerId, u32)>,
    /// Fills events until `Event::attach` gives them the real one.
    unattached: Handle,
    local: BTreeMap<u16, Local>,
    last_id: u16,
    spent: Option<Instant>,
    incoming: BTreeMap<Key, Incoming>,
    closed: VecDeque<Key>,
}
impl Streams {
    pub fn new(role: Role, limits: &Limits) -> Self {
        Self {
            role,
            most: limits.streams.into(),
            most_incoming: usize::from(limits.incoming_streams).max(1),
            members: BTreeMap::new(),
            seats: BTreeMap::new(),
            speakers: BTreeMap::new(),
            lingering: BTreeSet::new(),
            quick: BTreeSet::new(),
            rooms: BTreeMap::new(),
            unattached: Handle::new().0,
            local: BTreeMap::new(),
            last_id: 0,
            spent: None,
            incoming: BTreeMap::new(),
            closed: VecDeque::new(),
        }
    }

    fn room(&self, id: RoomId, era: u32) -> Room {
        Room {
            id,
            handle: self.unattached.at(era),
        }
    }

    // ---- what a client does ----

    fn open(
        &mut self,
        now: Instant,
        room: RoomId,
        kind: StreamKind,
        out: &mut Out,
    ) -> Result<(StreamId, Over), StreamError> {
        let &(server, _) = self.rooms.get(&room).ok_or(StreamError::NotInRoom)?;
        if !self.knows(server, kind) {
            return Err(StreamError::Unsupported);
        }
        self.sweep(out);
        if self.local.len() >= self.most {
            return Err(StreamError::TooMany);
        }
        // All ids of a session used up.
        let id = self.last_id.checked_add(1).ok_or(StreamError::TooMany)?;
        if !CLIENT_OPENS.take(&mut self.spent, now) {
            return Err(StreamError::TooFast);
        }
        self.last_id = id;
        let over = Over::default();
        let local = Local {
            room,
            kind,
            over: over.clone(),
        };
        self.local.insert(id, local);
        let mut message = vec![OPEN];
        message.extend(room.0.to_be_bytes());
        message.extend(id.to_be_bytes());
        message.push(kind.byte());
        out.send(server, Channel::Messages, message);
        Ok((StreamId(id), over))
    }

    fn send(
        &mut self,
        id: StreamId,
        over: &Over,
        number: u32,
        micros: u64,
        data: &[u8],
        out: &mut Out,
    ) {
        // The flag tells a stream of an earlier session from one with the same id now.
        let Some(local) = self.local.get(&id.0) else {
            return;
        };
        let Some(&(server, _)) = self.rooms.get(&local.room) else {
            return;
        };
        if !Arc::ptr_eq(&local.over, over) || data.len() > local.kind.max_frame() {
            return;
        }
        let kind = match local.kind {
            StreamKind::Voice => VOICE,
            StreamKind::Video => VIDEO,
            StreamKind::Data => QUICK,
        };
        let mut message = Vec::with_capacity(17 + data.len());
        message.push(kind);
        message.extend(local.room.0.to_be_bytes());
        message.extend(id.0.to_be_bytes());
        message.extend(number.to_be_bytes());
        message.extend(micros.to_be_bytes());
        message.extend(data);
        out.send(server, local.kind.channel(), message);
    }

    fn close(&mut self, id: StreamId, over: &Over, out: &mut Out) {
        if self
            .local
            .get(&id.0)
            .is_some_and(|l| Arc::ptr_eq(&l.over, over))
        {
            over.store(true, Relaxed);
            self.sweep(out);
        }
    }

    /// Tell the server about the streams that are over.
    fn sweep(&mut self, out: &mut Out) {
        let rooms = &self.rooms;
        self.local.retain(|&id, l| {
            let over = l.over.load(Relaxed);
            if over && let Some(&(server, _)) = rooms.get(&l.room) {
                let mut message = vec![CLOSE];
                message.extend(l.room.0.to_be_bytes());
                message.extend(id.to_be_bytes());
                out.send(server, Channel::Messages, message);
            }
            !over
        });
    }

    /// Whether this peer may hear of such a stream. Another kind than it knows would end its
    /// session.
    fn knows(&self, peer: PeerId, kind: StreamKind) -> bool {
        kind != StreamKind::Data || self.quick.contains(&peer)
    }

    // ---- what a server does ----

    fn route(&mut self, room: RoomId, member: MemberId, stream: Option<StreamId>, route: Route) {
        let Some(m) = self.members.get_mut(&(room, member)) else {
            return;
        };
        let Some(stream) = stream else {
            m.heard_by = listeners(route);
            return;
        };
        let source = self
            .speakers
            .get_mut(&m.peer)
            .and_then(|s| s.sources.get_mut(&stream.0));
        if let Some(source) = source
            && source.room == room
        {
            source.heard_by = Some(listeners(route));
        }
    }

    fn client_said(
        &mut self,
        now: Instant,
        peer: PeerId,
        kind: u8,
        body: &[u8],
        out: &mut Out,
    ) -> Result<(), Violation> {
        let mut r = Reader(body);
        let room = RoomId(r.u16().ok_or(Violation)?);
        let id = r.u16().ok_or(Violation)?;
        match kind {
            OPEN => {
                let kind = r.u8().and_then(StreamKind::from_byte).ok_or(Violation)?;
                if !r.0.is_empty() {
                    return Err(Violation);
                }
                self.opened(now, peer, room, id, kind, out)
            }
            CLOSE => {
                if !r.0.is_empty() {
                    return Err(Violation);
                }
                let speaker = self.speakers.get_mut(&peer).ok_or(Violation)?;
                // The open came before on the same channel.
                if id > speaker.opened {
                    return Err(Violation);
                }
                self.close_later(now, peer, room, id, out);
                Ok(())
            }
            VOICE | VIDEO | QUICK => {
                let media = match kind {
                    VOICE => StreamKind::Voice,
                    QUICK => StreamKind::Data,
                    _ => StreamKind::Video,
                };
                let header = r.bytes(12).ok_or(Violation)?;
                if id == 0 || r.0.len() > media.max_frame() {
                    return Err(Violation);
                }
                self.relay(now, peer, room, id, media, header, r.0, out)
            }
            _ => Err(Violation),
        }
    }

    fn opened(
        &mut self,
        now: Instant,
        peer: PeerId,
        room: RoomId,
        id: u16,
        kind: StreamKind,
        out: &mut Out,
    ) -> Result<(), Violation> {
        let speaker = self.speakers.entry(peer).or_default();
        if id <= speaker.opened {
            return Err(Violation);
        }
        speaker.opened = id;
        if let Some(source) = speaker.sources.get(&id) {
            // Its frames came first.
            let same = source.kind == kind && source.room == room;
            return same.then_some(()).ok_or(Violation);
        }
        // Too many is refused and not punished: the other side may allow more than we do.
        let open = speaker.live().filter(|&(&other, _)| other <= id).count();
        if open < self.most && speaker.live().count() < 2 * self.most {
            self.add(now, peer, room, id, kind, out);
        }
        Ok(())
    }

    /// Keep a new stream and tell the room, if the peer is in it.
    fn add(
        &mut self,
        now: Instant,
        peer: PeerId,
        room: RoomId,
        id: u16,
        kind: StreamKind,
        out: &mut Out,
    ) {
        // Not in the room any more.
        let Some(&member) = self.seats.get(&(peer, room)) else {
            return;
        };
        let speaker = self.speakers.entry(peer).or_default();
        let muted = !SERVER_OPENS.take(&mut speaker.spent, now);
        let source = Source {
            room,
            member,
            kind,
            heard_by: None,
            muted,
            closing: None,
        };
        speaker.sources.insert(id, source);
        if muted {
            return;
        }
        for (&(_, other), m) in members_of(&self.members, room) {
            if other != member && self.knows(m.peer, kind) {
                out.send(m.peer, Channel::Messages, opened(room, member, id, kind));
            }
        }
        out.event(Event::StreamOpened {
            room: self.room(room, 0),
            from: member,
            stream: StreamId(id),
            kind,
        });
    }

    fn close_later(&mut self, now: Instant, peer: PeerId, room: RoomId, id: u16, out: &mut Out) {
        let Some(speaker) = self.speakers.get_mut(&peer) else {
            return;
        };
        let source = speaker.sources.get_mut(&id);
        let Some(source) = source.filter(|s| s.room == room && s.closing.is_none()) else {
            return;
        };
        let end = now + LINGER;
        source.closing = Some(end);
        self.lingering.insert((end, peer, id));
        // Only so many may linger. The one that has longest ends now.
        let closing = (speaker.sources.iter()).filter_map(|(&id, s)| Some((s.closing?, id)));
        if closing.clone().count() > self.most
            && let Some((end, id)) = closing.min()
        {
            self.lingering.remove(&(end, peer, id));
            self.remove(peer, id, out);
        }
    }

    fn remove(&mut self, peer: PeerId, id: u16, out: &mut Out) {
        let speaker = self.speakers.get_mut(&peer);
        if let Some(source) = speaker.and_then(|s| s.sources.remove(&id)) {
            self.ended(id, &source, out);
        }
    }

    /// End the streams that have lingered long enough. Returns when the next one has.
    fn expire(&mut self, now: Instant, out: &mut Out) -> Option<Instant> {
        while let Some(&(end, peer, id)) = self.lingering.first() {
            if end > now {
                return Some(end);
            }
            self.lingering.pop_first();
            // It may be gone already, with its member.
            let speaker = self.speakers.get(&peer);
            if speaker.is_some_and(|s| s.sources.get(&id).is_some_and(|s| s.closing == Some(end))) {
                self.remove(peer, id, out);
            }
        }
        None
    }

    fn ended(&self, id: u16, source: &Source, out: &mut Out) {
        if source.muted {
            return;
        }
        let (room, member) = (source.room, source.member);
        for (&(_, other), m) in members_of(&self.members, room) {
            if other != member && self.knows(m.peer, source.kind) {
                let mut message = vec![CLOSED];
                message.extend(room.0.to_be_bytes());
                message.extend(member.0.to_be_bytes());
                message.extend(id.to_be_bytes());
                out.send(m.peer, Channel::Messages, message);
            }
        }
        out.event(Event::StreamClosed {
            room: self.room(room, 0),
            from: member,
            stream: StreamId(id),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn relay(
        &mut self,
        now: Instant,
        peer: PeerId,
        room: RoomId,
        id: u16,
        kind: StreamKind,
        header: &[u8],
        data: &[u8],
        out: &mut Out,
    ) -> Result<(), Violation> {
        let speaker = self.speakers.entry(peer).or_default();
        if !speaker.sources.contains_key(&id) {
            // It may have overtaken its open. Only so many can be ahead.
            let ahead = id > speaker.opened
                && speaker.live().count() < 2 * self.most
                && speaker.sources.range(speaker.opened + 1..).count() < self.most;
            if ahead {
                self.add(now, peer, room, id, kind, out);
            }
        }
        let Some(speaker) = self.speakers.get_mut(&peer) else {
            return Ok(());
        };
        let Some(source) = speaker.sources.get(&id) else {
            return Ok(());
        };
        if source.kind != kind {
            return Err(Violation);
        }
        if source.room != room || source.muted || source.over(now) {
            return Ok(());
        }
        if !speaker.afford(now, HEADER + data.len()) {
            return Ok(());
        }
        let Some(source) = speaker.sources.get(&id) else {
            return Ok(());
        };
        let member = source.member;
        let Some(sender) = self.members.get(&(room, member)) else {
            return Ok(());
        };
        let heard_by = source.heard_by.as_ref().unwrap_or(&sender.heard_by);
        let mut message = Vec::with_capacity(HEADER + data.len());
        message.push(match kind {
            StreamKind::Voice => HEARD_VOICE,
            StreamKind::Video => HEARD_VIDEO,
            StreamKind::Data => HEARD_DATA,
        });
        message.extend(room.0.to_be_bytes());
        message.extend(member.0.to_be_bytes());
        message.extend(id.to_be_bytes());
        message.extend(header);
        message.extend(data);
        // One copy for every listener.
        for (&(_, other), m) in members_of(&self.members, room) {
            let knows = kind != StreamKind::Data || self.quick.contains(&m.peer);
            if other != member && knows && heard_by.as_ref().is_none_or(|l| l.contains(&other)) {
                out.send(m.peer, kind.channel(), message.clone());
            }
        }
        Ok(())
    }

    /// A member left: its streams are over, and it hears nothing any more.
    fn left(&mut self, peer: PeerId, room: RoomId, out: &mut Out) {
        let Some(member) = self.seats.remove(&(peer, room)) else {
            return;
        };
        self.members.remove(&(room, member));
        let Some(speaker) = self.speakers.get_mut(&peer) else {
            return;
        };
        let ids: Vec<_> = (speaker.sources.iter())
            .filter(|(_, s)| s.room == room)
            .map(|(&id, _)| id)
            .collect();
        let sources: Vec<_> = (ids.iter())
            .filter_map(|id| speaker.sources.remove_entry(id))
            .collect();
        for (id, source) in sources {
            self.ended(id, &source, out);
        }
    }

    fn entered(&mut self, m: Membership, out: &mut Out) {
        let Membership {
            peer, room, member, ..
        } = m;
        self.seats.insert((peer, room), member);
        let new = Member {
            peer,
            heard_by: None,
        };
        self.members.insert((room, member), new);
        // Tell the newcomer who is already talking.
        for (&(_, other), m) in members_of(&self.members, room) {
            let Some(speaker) = self.speakers.get(&m.peer).filter(|_| other != member) else {
                continue;
            };
            for (&id, s) in &speaker.sources {
                if s.room == room && !s.muted && self.knows(peer, s.kind) {
                    out.send(peer, Channel::Messages, opened(room, other, id, s.kind));
                }
            }
        }
    }

    // ---- what a client hears ----

    fn server_said(
        &mut self,
        now: Instant,
        kind: u8,
        body: &[u8],
        out: &mut Out,
    ) -> Result<(), Violation> {
        let mut r = Reader(body);
        let room = RoomId(r.u16().ok_or(Violation)?);
        let member = MemberId(r.u32().ok_or(Violation)?);
        let key = (room, member, r.u16().ok_or(Violation)?);
        let inside = self.rooms.contains_key(&room);
        match kind {
            OPENED => {
                let media = r.u8().and_then(StreamKind::from_byte).ok_or(Violation)?;
                if !r.0.is_empty() {
                    return Err(Violation);
                }
                if inside {
                    self.incoming(now, key, media, out);
                }
            }
            CLOSED => {
                if !r.0.is_empty() {
                    return Err(Violation);
                }
                if inside {
                    self.finish(now, key);
                }
            }
            HEARD_VOICE | HEARD_VIDEO | HEARD_DATA => {
                let media = match kind {
                    HEARD_VOICE => StreamKind::Voice,
                    HEARD_DATA => StreamKind::Data,
                    _ => StreamKind::Video,
                };
                let number = r.u32().ok_or(Violation)?;
                let micros = r.u64().ok_or(Violation)?;
                if r.0.len() > media.max_frame() {
                    return Err(Violation);
                }
                if !inside {
                    return Ok(());
                }
                let Some(stream) = self.incoming(now, key, media, out) else {
                    return Ok(());
                };
                let frame = Frame {
                    number,
                    captured_at: Duration::from_micros(micros),
                    data: r.0.to_vec(),
                };
                if stream.closing.is_some_and(|end| end <= now) {
                    return Ok(());
                }
                if media == StreamKind::Voice {
                    stream.voice.push(now, frame);
                } else if media == StreamKind::Data
                    || stream.newest.is_none_or(|n| newer(number, n))
                {
                    stream.newest = Some(number);
                    out.event(heard(stream.room.clone(), key, media, frame));
                }
            }
            _ => return Err(Violation),
        }
        Ok(())
    }

    /// The stream of somebody else, new if need be. `None` if it was closed, or the server
    /// says one thing and then another about it.
    fn incoming(
        &mut self,
        now: Instant,
        key: Key,
        kind: StreamKind,
        out: &mut Out,
    ) -> Option<&mut Incoming> {
        if !self.incoming.contains_key(&key) {
            self.rooms.get(&key.0)?;
            if self.closed.contains(&key) {
                return None;
            }
            if self.incoming.len() >= self.most_incoming {
                // Make room by giving up the one that has been silent the longest.
                let quiet = self.incoming.iter().min_by_key(|(_, s)| s.heard);
                let quiet = *quiet?.0;
                if let Some(old) = self.incoming.remove(&quiet) {
                    out.event(closed(old.room, quiet));
                    if old.closing.is_some() {
                        self.remember(quiet);
                    }
                }
            }
            let &(_, era) = self.rooms.get(&key.0)?;
            let room = self.room(key.0, era);
            let new = Incoming {
                room: room.clone(),
                kind,
                voice: Jitter::default(),
                newest: None,
                heard: now,
                closing: None,
            };
            self.incoming.insert(key, new);
            let (_, from, stream) = key;
            out.event(Event::StreamOpened {
                room,
                from,
                stream: StreamId(stream),
                kind,
            });
        }
        let stream = self.incoming.get_mut(&key).filter(|s| s.kind == kind)?;
        stream.heard = now;
        Some(stream)
    }

    /// The sender closed a stream. Late frames are still welcome for a moment.
    fn finish(&mut self, now: Instant, key: Key) {
        match self.incoming.get_mut(&key) {
            Some(s) => {
                s.closing.get_or_insert(now + LINGER);
            }
            None => self.remember(key),
        }
    }
    fn remember(&mut self, key: Key) {
        if self.closed.contains(&key) {
            return;
        }
        if self.closed.len() >= REMEMBERED {
            self.closed.pop_front();
        }
        self.closed.push_back(key);
    }

    /// This client left a room.
    fn leave(&mut self, room: RoomId, out: &mut Out) {
        self.rooms.remove(&room);
        self.local.retain(|_, l| {
            if l.room == room {
                l.over.store(true, Relaxed);
            }
            l.room != room
        });
        self.incoming.retain(|&key, stream| {
            if key.0 == room {
                out.event(closed(stream.room.clone(), key));
            }
            key.0 != room
        });
        self.closed.retain(|key| key.0 != room);
    }

    fn play(&mut self, now: Instant, out: &mut Out) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut done = vec![];
        for (&key, stream) in &mut self.incoming {
            while let Some(frame) = stream.voice.pop(now) {
                out.event(heard(stream.room.clone(), key, StreamKind::Voice, frame));
            }
            let mut wake = stream.voice.wake();
            match stream.closing {
                Some(end) if end > now => wake = Some(wake.map_or(end, |w| w.min(end))),
                Some(_) if wake.is_none() => done.push(key),
                _ => {}
            }
            next = [next, wake].into_iter().flatten().min();
        }
        for key in done {
            if let Some(stream) = self.incoming.remove(&key) {
                out.event(closed(stream.room, key));
            }
            self.remember(key);
        }
        next
    }
}

fn members_of(
    members: &BTreeMap<(RoomId, MemberId), Member>,
    room: RoomId,
) -> impl Iterator<Item = (&(RoomId, MemberId), &Member)> {
    members.range((room, MemberId(0))..=(room, MemberId(u32::MAX)))
}
fn opened(room: RoomId, member: MemberId, id: u16, kind: StreamKind) -> Vec<u8> {
    let mut message = vec![OPENED];
    message.extend(room.0.to_be_bytes());
    message.extend(member.0.to_be_bytes());
    message.extend(id.to_be_bytes());
    message.push(kind.byte());
    message
}
fn heard(room: Room, (_, from, stream): Key, kind: StreamKind, frame: Frame) -> Event {
    Event::Stream {
        room,
        from,
        stream: StreamId(stream),
        kind,
        frame,
    }
}
fn closed(room: Room, (_, from, stream): Key) -> Event {
    Event::StreamClosed {
        room,
        from,
        stream: StreamId(stream),
    }
}

impl Part for Streams {
    fn came(&mut self, _now: Instant, peer: PeerId, agreed: &Agreed, _out: &mut Out) {
        if agreed.features & DATA != 0 {
            self.quick.insert(peer);
        }
    }
    fn receive(
        &mut self,
        now: Instant,
        from: PeerId,
        kind: u8,
        body: &[u8],
        out: &mut Out,
    ) -> Result<(), Violation> {
        match self.role {
            Role::Server => self.client_said(now, from, kind, body, out),
            Role::Client => self.server_said(now, kind, body, out),
        }
    }
    fn moved(&mut self, _now: Instant, m: Membership, out: &mut Out) {
        match (self.role, m.inside) {
            (Role::Server, true) => self.entered(m, out),
            (Role::Server, false) => self.left(m.peer, m.room, out),
            (Role::Client, true) => {
                self.rooms.insert(m.room, (m.peer, m.era));
            }
            (Role::Client, false) => self.leave(m.room, out),
        }
    }
    fn tick(&mut self, now: Instant, out: &mut Out) -> Option<Instant> {
        self.sweep(out);
        match self.role {
            Role::Server => self.expire(now, out),
            Role::Client => self.play(now, out),
        }
    }
    fn gone(&mut self, _now: Instant, peer: PeerId, out: &mut Out) {
        self.quick.remove(&peer);
        match self.role {
            Role::Server => {
                let rooms: Vec<_> = (self
                    .seats
                    .range((peer, RoomId(0))..=(peer, RoomId(u16::MAX))))
                .map(|(&(_, room), _)| room)
                .collect();
                for room in rooms {
                    self.left(peer, room, out);
                }
                self.speakers.remove(&peer);
            }
            Role::Client => {
                let rooms: Vec<_> = self.rooms.keys().copied().collect();
                for room in rooms {
                    self.leave(room, out);
                }
                // The next session starts over. Old handles are already marked as over.
                self.last_id = 0;
                self.spent = None;
            }
        }
    }
}

#[cfg(test)]
impl Streams {
    pub(crate) fn test_open(&mut self, now: Instant, room: RoomId, out: &mut Out) {
        self.open(now, room, StreamKind::Video, out).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Identity, Node,
        jitter::MAX_DELAY,
        sim::{Link, World},
    };
    use velark_native::PublicKey;

    const ROOM: RoomId = RoomId(1);
    const MS: Duration = Duration::from_millis(1);

    fn member(i: usize) -> MemberId {
        MemberId(i as u32 * 10)
    }

    /// A server and clients that are all in one room, without the part that would do this.
    struct Call {
        w: World,
        /// The server's name for each client, and the client's for the server.
        peers: Vec<(PeerId, PeerId)>,
        /// What each node has heard, and when.
        heard: Vec<Vec<(Instant, Event)>>,
    }
    impl Call {
        fn new(seed: u64, clients: usize, link: Link) -> Self {
            Self::with_old(seed, clients, link, &[])
        }
        /// The nodes in `old` are from before there were any features.
        fn with_old(seed: u64, clients: usize, link: Link, old: &[usize]) -> Self {
            let mut w = World::new(seed, clients, link);
            for &i in old {
                w.nodes[i].hub.without_features();
            }
            let connected = |e: &Event| match e {
                Event::Connected { peer, .. } => Some(*peer),
                _ => None,
            };
            let mut peers = vec![(PeerId(0), PeerId(0))];
            for i in 1..=clients {
                w.dial(i);
                let met =
                    |w: &mut World| w.nodes[0].events.len() == i && !w.nodes[i].events.is_empty();
                assert!(w.run(Duration::from_secs(20), met));
                let there = connected(&w.nodes[0].events[i - 1]).unwrap();
                peers.push((there, connected(&w.nodes[i].events[0]).unwrap()));
            }
            let mut call = Self {
                w,
                peers,
                heard: vec![vec![]; clients + 1],
            };
            for i in 1..=clients {
                call.join(i);
            }
            call.run(200 * MS);
            call
        }
        fn moved(&mut self, i: usize, inside: bool) {
            let (there, here) = self.peers[i];
            for (node, peer) in [(0, there), (i, here)] {
                let m = Membership {
                    room: ROOM,
                    peer,
                    member: member(i),
                    era: 0,
                    inside,
                };
                let now = self.w.now;
                self.w.nodes[node].hub.with(now, |_, _, out| out.moved(m));
            }
        }
        fn join(&mut self, i: usize) {
            self.moved(i, true);
        }
        fn with<T>(&mut self, i: usize, f: impl FnOnce(&mut Streams, Instant, &mut Out) -> T) -> T {
            let now = self.w.now;
            self.w.nodes[i]
                .hub
                .with(now, |p, now, out| f(&mut p.streams, now, out))
        }
        fn open(&mut self, i: usize, kind: StreamKind) -> (StreamId, Over) {
            self.with(i, |s, now, out| s.open(now, ROOM, kind, out))
                .unwrap()
        }
        fn push(&mut self, i: usize, stream: &(StreamId, Over), number: u32, captured: Duration) {
            let data = number.to_be_bytes();
            let micros = captured.as_micros() as u64;
            self.with(i, |s, _, out| {
                s.send(stream.0, &stream.1, number, micros, &data, out)
            });
        }
        fn run(&mut self, time: Duration) {
            let heard = &mut self.heard;
            self.w.run(time, |w| {
                for (i, n) in w.nodes.iter_mut().enumerate() {
                    heard[i].extend(n.events.drain(..).map(|e| (w.now, e)));
                }
                false
            });
        }
        /// Numbers and playout times of the frames that reached a node.
        fn frames(&self, i: usize) -> Vec<(u32, Instant)> {
            let all = self.heard[i].iter();
            all.filter_map(|(at, e)| match e {
                Event::Stream { frame, .. } => {
                    assert_eq!(frame.data, frame.number.to_be_bytes());
                    Some((frame.number, *at))
                }
                _ => None,
            })
            .collect()
        }
        fn count(&self, i: usize, f: impl Fn(&Event) -> bool) -> usize {
            self.heard[i].iter().filter(|(_, e)| f(e)).count()
        }
    }

    /// The limit that the buffer keeps: a frame plays at most 150 ms after it arrived, and
    /// at most 150 ms after the fastest path that the buffer knows of could have brought it.
    /// That is the fastest of the last 256 arrivals within 6 s, which can be well above the
    /// ideal path, so the delay against the ideal path has no tighter bound.
    fn check_the_limit(call: &mut Call, sent: &[Instant]) {
        let log = call.with(2, |s, _, _| {
            s.incoming.values().next().unwrap().voice.log.clone()
        });
        let transit = |&(n, at): &(u32, Instant)| at - sent[n as usize];
        for (number, played) in call.frames(2) {
            let arrived = log.iter().filter(|a| a.1 <= played).count();
            let own = log.iter().find(|a| a.0 == number).unwrap();
            assert!(
                played - own.1 <= MAX_DELAY + MS,
                "frame {number} held too long"
            );
            let newest = log[arrived - 1].1;
            let known = log[..arrived].iter().rev().take(256);
            let known = known.take_while(|a| newest - a.1 < Duration::from_secs(6));
            let fastest = known.map(transit).min().unwrap();
            let took = played - sent[number as usize];
            assert!(
                took <= fastest + MAX_DELAY + MS,
                "frame {number}: {took:?}, fastest {fastest:?}"
            );
        }
    }

    /// Talk for so many frames, 20 ms apart. Returns the percent that played and how long
    /// the slowest and the median one took.
    fn talk(seed: u64, link: Link, frames: u32) -> (f64, Duration, Duration) {
        let mut call = Call::new(seed, 2, link);
        let stream = call.open(1, StreamKind::Voice);
        let mut sent = vec![];
        for i in 0..frames {
            sent.push(call.w.now);
            call.push(1, &stream, i, Duration::from_secs(99) + i * 20 * MS);
            call.run(20 * MS);
        }
        call.run(Duration::from_secs(1));
        check_the_limit(&mut call, &sent);
        let played = call.frames(2);
        assert!(played.windows(2).all(|w| w[1].0 > w[0].0), "out of order");
        let mut took: Vec<_> = played
            .iter()
            .map(|&(n, at)| at - sent[n as usize])
            .collect();
        took.sort();
        let percent = 100.0 * played.len() as f64 / f64::from(frames);
        (percent, took[took.len() - 1], took[took.len() / 2])
    }

    #[test]
    fn data_is_handed_over_at_once_and_every_piece_once() {
        for seed in 1..=20 {
            let mut call = Call::new(seed, 3, Link::bad(5));
            let stream = call.open(1, StreamKind::Data);
            let mut sent = vec![];
            for i in 0..500 {
                sent.push(call.w.now);
                call.push(1, &stream, i, Duration::ZERO);
                call.run(4 * MS);
            }
            call.run(Duration::from_secs(1));
            for listener in [2, 3] {
                let got = call.frames(listener);
                let mut numbers: Vec<_> = got.iter().map(|g| g.0).collect();
                assert!(!numbers.is_sorted(), "nothing was overtaken");
                numbers.sort();
                numbers.dedup();
                assert_eq!(numbers.len(), got.len(), "seed {seed}: one came twice");
                // Both legs lose some, and little of that comes a second time.
                assert!(got.len() >= 430, "seed {seed}: {} of 500", got.len());
                let mut took: Vec<_> = got.iter().map(|&(n, at)| at - sent[n as usize]).collect();
                took.sort();
                // Two legs of 20 to 60 ms, and no waiting for anything.
                let median = took[took.len() / 2];
                assert!(median < 90 * MS, "seed {seed}: {median:?}");
            }
        }
    }

    #[test]
    fn who_does_not_know_data_hears_nothing_of_it() {
        // Node 2 is old. Node 3 joins later and is old as well.
        let mut call = Call::with_old(5, 4, Link::good(), &[2, 3]);
        call.moved(3, false);
        let mic = call.open(1, StreamKind::Voice);
        let stream = call.open(1, StreamKind::Data);
        for i in 0..20 {
            call.push(1, &stream, i, Duration::ZERO);
            call.push(1, &mic, i, i * 20 * MS);
            call.run(20 * MS);
        }
        call.join(3);
        call.run(200 * MS);
        call.with(1, |s, _, out| s.close(stream.0, &stream.1, out));
        call.run(Duration::from_secs(2));
        let opened = |call: &Call, i| {
            call.count(i, |e| {
                matches!(
                    e,
                    Event::StreamOpened {
                        kind: StreamKind::Data,
                        ..
                    }
                )
            })
        };
        assert_eq!([0, 2, 3, 4].map(|i| opened(&call, i)), [1, 0, 0, 1]);
        let quick = |e: &Event| {
            matches!(
                e,
                Event::Stream {
                    kind: StreamKind::Data,
                    ..
                }
            )
        };
        assert_eq!([2, 3, 4].map(|i| call.count(i, quick)), [0, 0, 20]);
        let voice = |e: &Event| {
            matches!(
                e,
                Event::Stream {
                    kind: StreamKind::Voice,
                    ..
                }
            )
        };
        assert_eq!(call.count(2, voice), 20);
        assert_eq!(call.w.nodes[0].hub.sessions(), 4, "somebody was put out");
        // An old server says so at once.
        let mut call = Call::with_old(6, 1, Link::good(), &[0]);
        let opened = call.with(1, |s, now, out| s.open(now, ROOM, StreamKind::Data, out));
        assert_eq!(opened.map(|_| ()).unwrap_err(), StreamError::Unsupported);
        call.with(1, |s, now, out| {
            s.open(now, ROOM, StreamKind::Voice, out).map(|_| ())
        })
        .unwrap();
        call.run(Duration::from_secs(1));
        assert_eq!(call.w.nodes[0].hub.sessions(), 1);
    }

    /// Two legs of 20 ms each.
    const PATH: Duration = Duration::from_millis(40);

    #[test]
    fn voice_plays_in_order_and_in_time_on_a_bad_link() {
        for seed in 1..=30 {
            let loss = if seed % 2 == 0 { 10 } else { 20 };
            // `talk` checks the order and the limit.
            let (percent, ..) = talk(seed, Link::bad(loss), 300);
            // Both legs lose.
            let arrive = ((100 - loss) * (100 - loss)) as f64 / 100.0;
            assert!(percent > arrive - 6.0, "seed {seed}: {percent}");
        }
    }

    #[test]
    fn a_clean_link_adds_little_delay() {
        let (percent, worst, median) = talk(1, Link::good(), 500);
        println!(
            "clean: median added {:?}, worst {:?}",
            median - PATH,
            worst - PATH
        );
        assert_eq!(percent, 100.0);
        assert!(median <= PATH + 12 * MS, "{median:?}");
        assert!(worst <= PATH + 22 * MS, "{worst:?}");
    }

    #[test]
    fn a_routed_stream_reaches_only_its_listeners() {
        let mut call = Call::new(2, 4, Link::good());
        let route = |c: &mut Call, stream, route: Route| {
            c.with(0, |s, _, _| s.route(ROOM, member(1), stream, route))
        };
        // Set before the stream exists, so not even its first frame leaks.
        route(&mut call, None, Route::Only(vec![member(2), member(1)]));
        let first = call.open(1, StreamKind::Voice);
        let second = call.open(1, StreamKind::Video);
        call.push(1, &first, 0, Duration::ZERO);
        call.run(200 * MS);
        let got = |c: &Call| [1, 2, 3, 4].map(|i| c.frames(i).len());
        assert_eq!(got(&call), [0, 1, 0, 0]);
        route(&mut call, Some(second.0), Route::Only(vec![member(3)]));
        call.push(1, &first, 1, 200 * MS);
        call.push(1, &second, 2, Duration::ZERO);
        call.run(200 * MS);
        assert_eq!(got(&call), [0, 2, 1, 0]);
        route(&mut call, None, Route::Everyone);
        route(&mut call, Some(second.0), Route::Only(vec![]));
        call.push(1, &first, 3, 400 * MS);
        call.push(1, &second, 4, 200 * MS);
        call.run(200 * MS);
        assert_eq!(got(&call), [0, 3, 2, 1]);
    }

    #[test]
    fn newcomers_hear_of_streams_and_leaving_ends_them() {
        let mut call = Call::new(3, 3, Link::good());
        call.moved(3, false);
        call.run(200 * MS);
        let stream = call.open(1, StreamKind::Video);
        call.run(200 * MS);
        let opened = |e: &Event| matches!(e, Event::StreamOpened { .. });
        let closed = |e: &Event| matches!(e, Event::StreamClosed { .. });
        assert_eq!([0, 2, 3].map(|i| call.count(i, opened)), [1, 1, 0]);
        call.join(3);
        call.run(200 * MS);
        assert_eq!(call.count(3, opened), 1);
        call.moved(1, false);
        call.run(500 * MS);
        assert_eq!([0, 2, 3].map(|i| call.count(i, closed)), [1, 1, 1]);
        assert!(stream.1.load(Relaxed), "the handle knows");
        call.push(1, &stream, 0, Duration::ZERO);
        call.run(200 * MS);
        assert_eq!(call.frames(2).len(), 0);
    }

    #[test]
    fn a_lost_session_ends_its_streams_on_both_sides() {
        let mut call = Call::new(4, 2, Link::good());
        let stream = call.open(1, StreamKind::Voice);
        call.push(1, &stream, 0, Duration::ZERO);
        call.run(200 * MS);
        let there = call.peers[1].0;
        call.w.nodes[0].hub.disconnect(there, 1);
        call.run(Duration::from_secs(1));
        assert!(stream.1.load(Relaxed));
        let closed = |e: &Event| matches!(e, Event::StreamClosed { .. });
        assert_eq!([0, 2].map(|i| call.count(i, closed)), [1, 1]);
    }

    #[test]
    fn closing_tells_the_others_and_dropping_the_room_is_quiet() {
        let mut call = Call::new(5, 2, Link::bad(20));
        for _ in 0..5 {
            let stream = call.open(1, StreamKind::Voice);
            call.push(1, &stream, 0, Duration::ZERO);
            call.with(1, |s, _, out| s.close(stream.0, &stream.1, out));
            call.run(Duration::from_secs(2));
        }
        let closed = |e: &Event| matches!(e, Event::StreamClosed { .. });
        assert_eq!([0, 2].map(|i| call.count(i, closed)), [5, 5]);
        assert!(call.with(2, |s, _, _| s.incoming.is_empty()));
    }

    // ---- the part alone ----

    const PEER: PeerId = PeerId(1);

    struct Alone {
        part: Streams,
        out: Out,
        now: Instant,
    }
    impl Alone {
        fn new(role: Role, limits: Limits) -> Self {
            let mut alone = Self {
                part: Streams::new(role, &limits),
                out: Out::default(),
                now: Instant::now(),
            };
            match role {
                Role::Server => {
                    alone.enter(PEER, 10, true);
                    alone.enter(PeerId(2), 20, true);
                }
                Role::Client => alone.enter(PEER, 10, true),
            }
            alone
        }
        fn server() -> Self {
            Self::new(Role::Server, Limits::default())
        }
        fn client() -> Self {
            Self::new(Role::Client, Limits::default())
        }
        fn enter(&mut self, peer: PeerId, id: u32, inside: bool) {
            let m = Membership {
                room: ROOM,
                peer,
                member: MemberId(id),
                era: 0,
                inside,
            };
            self.part.moved(self.now, m, &mut self.out);
        }
        fn hear(&mut self, message: &[u8]) -> Result<(), Violation> {
            let (&kind, body) = message.split_first().unwrap();
            self.part.receive(self.now, PEER, kind, body, &mut self.out)
        }
        fn events(&mut self) -> Vec<Event> {
            std::mem::take(&mut self.out.events)
        }
        /// How many messages went out.
        fn sent(&mut self) -> usize {
            std::mem::take(&mut self.out.sends).len()
        }
        fn tick(&mut self, after: Duration) -> Option<Instant> {
            self.now += after;
            self.part.tick(self.now, &mut self.out)
        }
    }

    fn bytes(parts: &[&[u8]]) -> Vec<u8> {
        parts.concat()
    }
    fn open(id: u16, kind: u8) -> Vec<u8> {
        bytes(&[&[OPEN], &ROOM.0.to_be_bytes(), &id.to_be_bytes(), &[kind]])
    }
    fn close(id: u16) -> Vec<u8> {
        bytes(&[&[CLOSE], &ROOM.0.to_be_bytes(), &id.to_be_bytes()])
    }
    fn frame(kind: u8, room: u16, id: u16, number: u32, data: usize) -> Vec<u8> {
        let head = bytes(&[&[kind], &room.to_be_bytes(), &id.to_be_bytes()]);
        bytes(&[&head, &number.to_be_bytes(), &[0; 8], &vec![7; data]])
    }
    fn voice(id: u16) -> Vec<u8> {
        frame(VOICE, ROOM.0, id, 0, 3)
    }
    fn relayed(kind: u8, id: u16, number: u32) -> Vec<u8> {
        let head = bytes(&[&[kind], &ROOM.0.to_be_bytes(), &30u32.to_be_bytes()]);
        let micros = u64::from(number) * 20_000;
        bytes(&[
            &head,
            &id.to_be_bytes(),
            &number.to_be_bytes(),
            &micros.to_be_bytes(),
            b"hi",
        ])
    }
    fn announced(id: u16, kind: u8) -> Vec<u8> {
        let mut m = opened(ROOM, MemberId(30), id, StreamKind::Voice);
        *m.last_mut().unwrap() = kind;
        m
    }
    fn gone(id: u16) -> Vec<u8> {
        let head = bytes(&[&[CLOSED], &ROOM.0.to_be_bytes(), &30u32.to_be_bytes()]);
        bytes(&[&head, &id.to_be_bytes()])
    }

    /// It is dropped to make room while it waits for its last frames.
    #[test]
    fn a_closed_stream_that_had_to_make_room_does_not_come_back() {
        let limits = Limits {
            incoming_streams: 1,
            ..Limits::default()
        };
        let mut c = Alone::new(Role::Client, limits);
        c.hear(&announced(1, 0)).unwrap();
        c.hear(&gone(1)).unwrap();
        c.hear(&announced(2, 0)).unwrap();
        c.events();
        c.hear(&relayed(HEARD_VOICE, 1, 0)).unwrap();
        assert_eq!(c.events(), []);
        // One that is still open does.
        c.hear(&announced(3, 0)).unwrap();
        c.events();
        c.hear(&relayed(HEARD_VOICE, 2, 0)).unwrap();
        let back = |e: &Event| matches!(e, Event::StreamOpened { stream, .. } if stream.0 == 2);
        assert!(c.events().iter().any(back));
    }

    #[test]
    fn cut_off_and_misdirected_messages_are_violations() {
        // With how much of each must be there.
        let client_says = [(open(1, 0), 6), (close(1), 5), (voice(1), 17)];
        let server_says = [
            (announced(1, 0), 10),
            (gone(1), 9),
            (relayed(HEARD_VOICE, 1, 0), 21),
            (relayed(HEARD_VIDEO, 2, 0), 21),
        ];
        for (role, says, others) in [
            (Role::Server, &client_says[..], &server_says[..]),
            (Role::Client, &server_says[..], &client_says[..]),
        ] {
            for (message, needed) in says {
                for n in 1..*needed {
                    let mut a = Alone::new(role, Limits::default());
                    assert_eq!(a.hear(&message[..n]), Err(Violation), "{message:?} {n}");
                }
            }
            for (message, _) in others {
                let mut a = Alone::new(role, Limits::default());
                assert_eq!(a.hear(message), Err(Violation), "{message:?}");
            }
            let mut a = Alone::new(role, Limits::default());
            assert_eq!(a.hear(&[0x4f, 0, 1, 0, 1, 0, 0, 0, 0]), Err(Violation));
        }
    }

    #[test]
    fn impossible_ids_and_sizes_are_violations() {
        let cases: [&[Vec<u8>]; 9] = [
            &[open(0, 0)],
            &[open(2, 0), open(2, 0)],
            &[open(1, 3)],
            &[bytes(&[&open(1, 0), &[0]])],
            &[close(1)],
            &[open(1, 0), close(2)],
            &[voice(0)],
            &[open(1, 1), voice(1)],
            &[frame(VOICE, 1, 1, 0, MAX_VOICE + 1)],
        ];
        for case in cases {
            let mut a = Alone::server();
            let (last, first) = case.split_last().unwrap();
            for message in first {
                a.hear(message).unwrap();
            }
            assert_eq!(a.hear(last), Err(Violation), "{case:?}");
        }
        let mut a = Alone::server();
        a.hear(&frame(VOICE, 1, 1, 0, MAX_VOICE)).unwrap();
        a.hear(&frame(VIDEO, 1, 2, 0, MAX_VIDEO)).unwrap();
        assert_eq!(
            a.hear(&frame(VIDEO, 1, 3, 0, MAX_VIDEO + 1)),
            Err(Violation)
        );
        let mut c = Alone::client();
        assert_eq!(c.hear(&announced(1, 9)), Err(Violation));
    }

    #[test]
    fn a_forged_room_or_stream_reaches_nobody_and_members_are_stamped() {
        let mut a = Alone::server();
        a.hear(&open(1, 0)).unwrap();
        a.sent();
        // A room that the peer is not in, and a stream that is in another room.
        for message in [frame(VOICE, 9, 1, 0, 3), frame(VOICE, 9, 2, 0, 3)] {
            assert_eq!(a.hear(&message), Ok(()));
            assert_eq!(a.sent(), 0);
        }
        a.hear(&voice(1)).unwrap();
        let (to, channel, message) = a.out.sends.pop().unwrap();
        assert_eq!((to, channel), (PeerId(2), Channel::Voice));
        // Whatever the client thinks, this is member 10.
        assert_eq!(message[..7], [HEARD_VOICE, 0, 1, 0, 0, 0, 10]);
    }

    #[test]
    fn a_frame_may_overtake_its_open_but_not_outlive_its_close() {
        let mut a = Alone::server();
        a.hear(&voice(1)).unwrap();
        assert_eq!(a.sent(), 2, "told and relayed");
        a.hear(&open(1, 0)).unwrap();
        assert_eq!((a.sent(), a.events().len()), (0, 1));
        a.hear(&close(1)).unwrap();
        a.tick(LINGER);
        assert_eq!(a.sent(), 1);
        a.hear(&voice(1)).unwrap();
        assert_eq!(a.sent(), 0);

        let mut c = Alone::client();
        c.hear(&relayed(HEARD_VOICE, 1, 0)).unwrap();
        c.hear(&announced(1, 0)).unwrap();
        assert!(matches!(c.events()[..], [Event::StreamOpened { .. }]));
        c.hear(&gone(1)).unwrap();
        assert!(c.events().is_empty(), "still to play");
        c.tick(20 * MS);
        assert!(matches!(c.events()[..], [Event::Stream { .. }]));
        c.tick(LINGER);
        assert!(matches!(c.events()[..], [Event::StreamClosed { .. }]));
        c.hear(&relayed(HEARD_VOICE, 1, 1)).unwrap();
        c.hear(&announced(1, 0)).unwrap();
        assert_eq!((c.tick(MS), c.events().len()), (None, 0));
    }

    #[test]
    fn the_wake_time_is_the_playout_time_and_none_when_idle() {
        let mut c = Alone::client();
        assert_eq!(c.tick(MS), None);
        c.hear(&relayed(HEARD_VOICE, 1, 0)).unwrap();
        c.events();
        let due = c.tick(Duration::ZERO).unwrap();
        assert_eq!(due - c.now, 20 * MS);
        c.tick(due - c.now - MS);
        assert!(c.events().is_empty());
        assert_eq!(c.tick(MS), None);
        assert_eq!(c.events().len(), 1);
    }

    #[test]
    fn a_frame_for_a_room_we_are_not_in_is_ignored() {
        let mut c = Alone::client();
        c.enter(PEER, 10, false);
        c.hear(&announced(1, 0)).unwrap();
        c.hear(&relayed(HEARD_VIDEO, 2, 0)).unwrap();
        c.hear(&gone(3)).unwrap();
        assert!(c.events().is_empty() && c.part.incoming.is_empty());
        assert!(c.part.closed.is_empty());
    }

    #[test]
    fn only_newer_video_is_shown_and_without_delay() {
        let mut c = Alone::client();
        for number in [u32::MAX - 1, 0, u32::MAX, 0, 2, 1] {
            c.hear(&relayed(HEARD_VIDEO, 1, number)).unwrap();
        }
        let shown: Vec<_> = c
            .events()
            .into_iter()
            .filter_map(|e| match e {
                Event::Stream { frame, .. } => Some(frame.number),
                _ => None,
            })
            .collect();
        assert_eq!(shown, [u32::MAX - 1, 0, 2]);
        assert_eq!(c.tick(MS), None);
    }

    #[test]
    fn a_client_opens_only_so_many_so_fast() {
        let mut c = Alone::client();
        let open = |c: &mut Alone| c.part.open(c.now, ROOM, StreamKind::Voice, &mut c.out);
        let mut all: Vec<_> = (0..8).map(|_| open(&mut c).unwrap()).collect();
        assert_eq!(open(&mut c).unwrap_err(), StreamError::TooMany);
        for _ in 0..8 {
            all.remove(0).1.store(true, Relaxed);
            all.push(open(&mut c).unwrap());
        }
        all.remove(0).1.store(true, Relaxed);
        assert_eq!(open(&mut c).unwrap_err(), StreamError::TooFast);
        c.now += Duration::from_secs(1);
        assert!(open(&mut c).is_ok());
        c.enter(PEER, 10, false);
        assert_eq!(open(&mut c).unwrap_err(), StreamError::NotInRoom);
        assert!(all.iter().all(|s| s.1.load(Relaxed)));
    }

    #[test]
    fn a_server_keeps_and_announces_only_so_much() {
        let mut a = Alone::server();
        for id in 1..=20 {
            a.hear(&open(id, 0)).unwrap();
        }
        assert_eq!((a.sent(), a.events().len()), (8, 8));
        // Frames that run ahead of their opens have the same bound.
        for id in 21..=60 {
            a.hear(&voice(id)).unwrap();
        }
        assert_eq!(a.part.speakers[&PEER].sources.len(), 16);
        // A stream past the limit stays silent, without a violation.
        a.sent();
        a.hear(&voice(9)).unwrap();
        assert_eq!(a.sent(), 0);
        // Nor does skipping the opens of streams that ran ahead add up.
        for round in 1..100 {
            for i in 0..9 {
                a.hear(&voice(round * 100 + i)).unwrap();
            }
            a.hear(&open(round * 100 + 50, 0)).unwrap();
        }
        assert!(a.part.speakers[&PEER].sources.len() <= 16);
        // Opening and closing in a loop stops reaching the others.
        let mut a = Alone::server();
        for id in 1..=1000 {
            a.hear(&open(id, 0)).unwrap();
            a.hear(&close(id)).unwrap();
        }
        a.tick(LINGER);
        assert_eq!(a.sent(), 2 * 48);
        a.now += Duration::from_secs(1);
        a.hear(&open(1001, 0)).unwrap();
        assert_eq!(a.sent(), 1);
    }

    #[test]
    fn a_client_keeps_only_so_much_of_a_hostile_server() {
        let limits = Limits {
            incoming_streams: 4,
            ..Limits::default()
        };
        let mut c = Alone::new(Role::Client, limits);
        for id in 0..1000 {
            c.now += MS;
            c.hear(&relayed(HEARD_VOICE, id, 0)).unwrap();
            c.hear(&gone(id.wrapping_add(10_000))).unwrap();
        }
        assert_eq!(c.part.incoming.len(), 4);
        assert_eq!(c.part.closed.len(), REMEMBERED);
        assert!(c.part.incoming.keys().all(|k| k.2 >= 996), "quietest go");
        // Video claimed for a voice stream is dropped.
        c.events();
        c.hear(&relayed(HEARD_VIDEO, 999, 5)).unwrap();
        assert!(c.events().is_empty());
    }

    #[test]
    fn a_route_names_only_so_many() {
        let names = (0..5000).map(MemberId).collect();
        assert_eq!(listeners(Route::Only(names)).unwrap().len(), MAX_LISTENERS);
    }

    #[test]
    fn the_end_of_a_sentence_survives_a_close_that_overtakes_it() {
        let (mut sent, mut got) = (0, 0);
        for seed in 1..6 {
            let mut call = Call::new(seed, 2, Link::bad(20));
            for spurt in 0..12 {
                let stream = call.open(1, StreamKind::Voice);
                for i in 0..5 {
                    call.push(1, &stream, i, (spurt * 100 + i) * 20 * MS);
                    call.run(20 * MS);
                }
                // The last frame and the close leave together.
                call.push(1, &stream, 5, (spurt * 100 + 5) * 20 * MS);
                call.with(1, |s, _, out| s.close(stream.0, &stream.1, out));
                call.run(Duration::from_secs(2));
                sent += 1;
                got += call.frames(2).iter().filter(|f| f.0 == 5).count();
                call.heard[2].clear();
            }
        }
        println!("last frames: {got} of {sent}");
        assert!(got * 100 >= sent * 90, "{got} of {sent}");
    }

    #[test]
    fn a_closed_stream_lingers_only_so_long() {
        let mut a = Alone::server();
        a.hear(&open(1, 0)).unwrap();
        a.sent();
        a.events();
        a.hear(&close(1)).unwrap();
        assert_eq!((a.sent(), a.events().len()), (0, 0), "not over yet");
        a.hear(&voice(1)).unwrap();
        assert_eq!(a.sent(), 1, "still relayed");
        let wake = a.tick(Duration::ZERO).unwrap();
        assert_eq!(wake - a.now, LINGER);
        assert_eq!(a.tick(LINGER), None);
        assert_eq!((a.sent(), a.events().len()), (1, 1));
        a.hear(&voice(1)).unwrap();
        assert_eq!(a.sent(), 0);

        let mut c = Alone::client();
        c.hear(&relayed(HEARD_VIDEO, 1, 0)).unwrap();
        c.hear(&gone(1)).unwrap();
        c.events();
        c.hear(&relayed(HEARD_VIDEO, 1, 1)).unwrap();
        assert_eq!(c.events().len(), 1, "still shown");
        assert_eq!(c.tick(LINGER), None);
        assert!(matches!(c.events()[..], [Event::StreamClosed { .. }]));
        c.hear(&relayed(HEARD_VIDEO, 1, 2)).unwrap();
        assert!(c.events().is_empty());
    }

    #[test]
    fn closing_in_a_loop_does_not_pile_up_lingering_streams() {
        let mut a = Alone::server();
        for id in 1..=1000 {
            a.hear(&open(id, 0)).unwrap();
            a.hear(&close(id)).unwrap();
            assert!(a.part.speakers[&PEER].sources.len() <= 16);
        }
        // A new stream is not refused because closed ones are still about.
        a.now += Duration::from_secs(10);
        a.sent();
        a.hear(&open(1001, 0)).unwrap();
        assert!(a.sent() >= 1);
    }

    #[test]
    fn a_flood_is_cut_to_the_ration_and_honest_use_is_not() {
        let mut a = Alone::server();
        let relayed = |a: &mut Alone, frames: u32, id: u16, data: usize, kind: u8| {
            a.sent();
            for n in 0..frames {
                a.hear(&frame(kind, ROOM.0, id, n, data)).unwrap();
            }
            a.sent()
        };
        a.hear(&open(1, 0)).unwrap();
        a.hear(&open(2, 0)).unwrap();
        a.hear(&open(3, 1)).unwrap();
        // Two streams share one ration.
        let both = relayed(&mut a, 800, 1, 1, VOICE) + relayed(&mut a, 800, 2, 1, VOICE);
        assert_eq!(both, FRAMES.burst as usize);
        a.now += 100 * MS;
        assert_eq!(relayed(&mut a, 800, 1, 1, VOICE), 100);
        a.now += Duration::from_secs(10);
        // Large frames run into the bytes first: 4 MB hold 19 of them.
        let bytes = relayed(&mut a, 100, 3, 200_000, VIDEO);
        assert_eq!(bytes, BYTES.burst as usize / (HEADER + 200_000));
        a.now += Duration::from_secs(10);
        // Ten seconds of four voices at 100 frames a second and 60 pictures at 48 Mbit/s.
        let mut through = 0;
        for tick in 0..1000u32 {
            a.now += 10 * MS;
            for _ in 0..4 {
                through += relayed(&mut a, 1, 1, 200, VOICE);
            }
            if tick % 5 < 3 {
                through += relayed(&mut a, 1, 3, 100_000, VIDEO);
            }
        }
        assert_eq!(through, 4600);
    }

    // ---- the handle ----

    #[test]
    fn a_stream_never_waits_and_closes_when_dropped() {
        let (handle, mut commands) = Handle::new();
        let stream = |id| Stream {
            id: StreamId(id),
            kind: StreamKind::Voice,
            over: Over::default(),
            next: AtomicU32::new(0),
            handle: handle.clone(),
        };
        let (first, second) = (stream(1), stream(2));
        let big = vec![0; MAX_VOICE + 1];
        assert_eq!(first.push(MS, &big), Err(StreamError::TooLarge));
        let mut queued = 0;
        while first.push(MS, b"x").is_ok() {
            queued += 1;
        }
        assert_eq!(first.push(MS, b"x"), Err(StreamError::Busy));
        assert!(queued >= 100);
        let over = second.over.clone();
        drop(second);
        assert!(over.load(Relaxed), "left for tick");
        while commands.try_recv().is_ok() {}
        let over = first.over.clone();
        drop(first);
        assert!(!over.load(Relaxed) && commands.try_recv().is_ok());
        drop(commands);
        assert_eq!(stream(3).push(MS, b"x"), Err(StreamError::Closed));
    }

    #[tokio::test]
    async fn voice_gets_from_one_node_to_another() {
        use tokio::time::timeout;
        async fn soon<T>(f: impl Future<Output = T>) -> T {
            timeout(Duration::from_secs(10), f).await.expect("stuck")
        }
        let limits = Limits::default();
        let identity = Identity::generate().unwrap();
        let key: PublicKey = identity.public();
        let ids = [0; 2].map(|_| Identity::generate().unwrap());
        let keys: Vec<_> = ids.iter().map(Identity::public).collect();
        let local = "127.0.0.1:0".parse().unwrap();
        let mut server = Node::listen(local, identity, keys, limits).await.unwrap();
        let (mut clients, mut rooms, mut members) = (vec![], vec![], vec![]);
        let mut server_room = None;
        for id in ids {
            let client = soon(Node::connect(server.local_addr(), key, id, limits))
                .await
                .unwrap();
            let asked = async {
                loop {
                    if let Event::JoinRequest(ask) = server.next().await.unwrap() {
                        break ask.accept().await.unwrap();
                    }
                }
            };
            let (joined, accepted) =
                soon(async { tokio::join!(client.join("call", b""), asked) }).await;
            loop {
                if let Event::MemberJoined { member, .. } = soon(server.next()).await.unwrap() {
                    members.push(member);
                    break;
                }
            }
            server_room = Some(accepted);
            rooms.push(joined.unwrap());
            clients.push(client);
        }
        let mic = soon(rooms[0].open_stream(StreamKind::Voice)).await.unwrap();
        let routed: Room = server_room.unwrap();
        soon(routed.route(members[0], Route::Only(vec![members[1]])))
            .await
            .unwrap();
        mic.push(MS, b"hello").unwrap();
        // Nothing else happens now, so the playout alarm alone has to deliver it.
        let frame = loop {
            let event = timeout(Duration::from_millis(500), clients[1].next()).await;
            if let Event::Stream { frame, .. } = event.expect("late").unwrap() {
                break frame;
            }
        };
        assert_eq!((frame.number, &frame.data[..]), (0, &b"hello"[..]));
        // The largest frames of both kinds pass the channels. A frame may be given up on a
        // busy machine, so it is pushed until one arrives.
        let screen = soon(rooms[0].open_stream(StreamKind::Video)).await.unwrap();
        for (stream, size) in [(&mic, MAX_VOICE), (&screen, MAX_VIDEO)] {
            soon(async {
                loop {
                    stream.push(MS, &vec![1; size]).unwrap();
                    let wait = Duration::from_millis(500);
                    let big = async {
                        loop {
                            let event = clients[1].next().await.unwrap();
                            if matches!(&event, Event::Stream { frame, .. } if frame.data.len() == size)
                            {
                                break;
                            }
                        }
                    };
                    if timeout(wait, big).await.is_ok() {
                        break;
                    }
                }
            })
            .await;
        }
        // A link that has gone quiet: the frame is handed to the part directly, so that no
        // datagram wakes the node and the playout alarm has to do it all.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut injected = relayed(HEARD_VOICE, 700, 0);
        injected[1..3].copy_from_slice(&rooms[1].id().0.to_be_bytes());
        clients[1]
            .handle()
            .with(move |p, now, out| {
                p.streams
                    .receive(now, PeerId(1), injected[0], &injected[1..], out)
            })
            .await
            .unwrap()
            .unwrap();
        loop {
            let event = timeout(Duration::from_millis(500), clients[1].next()).await;
            if let Event::Stream { .. } = event.expect("late").unwrap() {
                break;
            }
        }
        mic.close();
        loop {
            if let Event::StreamClosed { .. } = soon(clients[1].next()).await.unwrap() {
                break;
            }
        }
    }

    #[test]
    fn what_tells_of_streams_travels_in_order_with_the_join_answer() {
        let on_messages = |a: &mut Alone| {
            let sends = std::mem::take(&mut a.out.sends);
            assert!(!sends.is_empty());
            sends.iter().all(|s| s.1 == Channel::Messages)
        };
        let mut a = Alone::server();
        a.hear(&open(1, 0)).unwrap();
        assert!(on_messages(&mut a), "OPENED");
        a.enter(PeerId(3), 30, true);
        assert!(on_messages(&mut a), "OPENED for a newcomer");
        a.hear(&close(1)).unwrap();
        a.tick(LINGER);
        assert!(on_messages(&mut a), "CLOSED");
        // And the other way: a leave and rejoin must not be overtaken by an older open.
        let mut c = Alone::client();
        let opened = c.part.open(c.now, ROOM, StreamKind::Voice, &mut c.out);
        assert!(on_messages(&mut c), "OPEN");
        c.part.close(
            opened.unwrap().0,
            &c.part.local[&1].over.clone(),
            &mut c.out,
        );
        assert!(on_messages(&mut c), "CLOSE");
    }
}
