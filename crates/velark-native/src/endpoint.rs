//! Sans-I/O endpoint: session table, handshakes and packet demultiplexing.
use crate::{
    channel::ChannelConfig,
    connection::{CloseReason, Connection, Fatal, MAX_CHANNELS, SendError, Sent, Stats, Tuning},
    handshake::{COOKIE_REPLY, CookieJar, Identity, Init, Initiator, PublicKey, RESPONSE},
    wire::{
        F_PATH_CHALLENGE, MAX_DATAGRAM, PKT_COOKIE, PKT_DATA, PKT_INIT, PKT_RESPONSE, PathToken,
    },
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::SocketAddr,
    time::{Duration, Instant},
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_RETRY: Duration = Duration::from_millis(250);
/// An address can be probed with at most this many cookies per attempt.
const MAX_COOKIES: u8 = 8;
const MAX_IDLE: Duration = Duration::from_secs(60);

/// Opaque session handle, valid until its [`Event::Closed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConnId(u32);
impl ConnId {
    fn index(self) -> usize {
        (self.0 & 0xffff) as usize
    }
}

/// Endpoint settings. Defaults accept nobody and define no channels.
#[derive(Clone, Debug)]
pub struct Config {
    pub identity: Identity,
    /// Client keys allowed to connect. Empty means no inbound sessions.
    pub allowed_peers: HashSet<PublicKey>,
    pub channels: Vec<ChannelConfig>,
    /// Sessions of every kind, including unfinished handshakes. At most 65535.
    pub max_sessions: usize,
    /// Inbound sessions whose client has not yet proved possession of the keys.
    pub max_half_open: usize,
    pub max_sessions_per_peer: usize,
    /// Inbound handshakes that may reach public-key cryptography each second.
    pub handshakes_per_second: u32,
    /// Between 1 ms and 60 s.
    pub idle_timeout: Duration,
    /// Send a probe after this much silence, 1 ms to 60 s. Keeps NAT bindings alive.
    pub keepalive: Option<Duration>,
}
impl Config {
    pub fn new(identity: Identity, channels: Vec<ChannelConfig>) -> Self {
        Self {
            identity,
            allowed_peers: HashSet::new(),
            channels,
            max_sessions: 1024,
            max_half_open: 64,
            max_sessions_per_peer: 4,
            handshakes_per_second: 200,
            idle_timeout: Duration::from_secs(15),
            keepalive: Some(Duration::from_secs(5)),
        }
    }
    pub fn allow(mut self, peer: PublicKey) -> Self {
        self.allowed_peers.insert(peer);
        self
    }
    /// Payload bytes one session can be made to hold by its peer.
    pub fn receive_memory_per_session(&self) -> usize {
        self.channels
            .iter()
            .map(ChannelConfig::receive_memory)
            .sum()
    }
    fn check(&self) -> Result<(), ConfigError> {
        let mut ids = HashSet::new();
        if self.channels.len() > MAX_CHANNELS
            || !self.channels.iter().all(|c| c.valid() && ids.insert(c.id))
        {
            return Err(ConfigError::Channels);
        }
        if !(1..=0xffff).contains(&self.max_sessions)
            || self.idle_timeout < Duration::from_millis(1)
            || self.idle_timeout > MAX_IDLE
            || self
                .keepalive
                .is_some_and(|k| k < Duration::from_millis(1) || k > MAX_IDLE)
        {
            return Err(ConfigError::Limits);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// Duplicate ids, too many channels, or inconsistent limits.
    Channels,
    /// A limit is outside its documented range.
    Limits,
    /// The operating system's random source failed.
    Random,
}
impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Channels => "invalid channel configuration",
            Self::Limits => "limit out of range",
            Self::Random => "random source unavailable",
        })
    }
}
impl std::error::Error for ConfigError {}

/// Something for the application. Payloads borrow the receive buffer.
#[derive(Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// The peer proved possession of this static key and the session keys.
    Connected {
        conn: ConnId,
        peer: PublicKey,
    },
    Message {
        conn: ConnId,
        channel: u8,
        payload: &'a [u8],
    },
    Closed {
        conn: ConnId,
        reason: CloseReason,
    },
}

struct Dialing {
    initiator: Initiator,
    peer: PublicKey,
    deadline: Instant,
    retry_at: Instant,
    retry: Duration,
    cookies: u8,
    due: bool,
}
struct Session {
    conn: Connection,
    peer: PublicKey,
    opened: Instant,
    /// Present until the client's first authentic packet arrives.
    half_open: Option<HalfOpen>,
    /// Accepted here rather than dialed. Only such a peer may change its address.
    inbound: bool,
    /// An address the peer appeared at but has not yet proved to receive at.
    probe: Option<Probe>,
}
struct Probe {
    addr: SocketAddr,
    token: PathToken,
    due: bool,
}
struct HalfOpen {
    attempt: Attempt,
    response: [u8; RESPONSE],
}
type Attempt = (SocketAddr, u32, [u8; 8]);

enum Kind {
    Dialing(Box<Dialing>),
    Open(Box<Session>),
}
struct Entry {
    id: ConnId,
    addr: SocketAddr,
    /// Listed in `Endpoint::active`.
    queued: bool,
    kind: Kind,
}

/// A client, a server, or both, without any I/O.
pub struct Endpoint {
    config: Config,
    rng: SystemRandom,
    cookies: CookieJar,
    started: Instant,
    entries: Vec<Option<Entry>>,
    free: Vec<u16>,
    attempts: HashMap<Attempt, ConnId>,
    /// Sessions that may have something to transmit.
    active: VecDeque<ConnId>,
    /// Sessions removed outside an event callback.
    closed: Vec<(ConnId, CloseReason)>,
    /// Never later than the earliest real deadline.
    wake: Option<Instant>,
    /// When each entry needs its timer at the latest, by index. Scanning this is much
    /// cheaper than visiting every session.
    due: Vec<Instant>,
    handshake_credit: u32,
    credit_at: Instant,
}

impl Endpoint {
    pub fn new(now: Instant, config: Config) -> Result<Self, ConfigError> {
        config.check()?;
        let rng = SystemRandom::new();
        let mut key = [0; 32];
        rng.fill(&mut key).map_err(|_| ConfigError::Random)?;
        Ok(Self {
            cookies: CookieJar::new(&key),
            rng,
            started: now,
            entries: Vec::new(),
            free: Vec::new(),
            attempts: HashMap::new(),
            active: VecDeque::new(),
            closed: Vec::new(),
            wake: None,
            due: Vec::new(),
            handshake_credit: config.handshakes_per_second,
            credit_at: now,
            config,
        })
    }

    pub fn public_key(&self) -> PublicKey {
        self.config.identity.public()
    }
    pub fn sessions(&self) -> usize {
        self.entries.len() - self.free.len()
    }
    pub fn stats(&self, id: ConnId) -> Option<Stats> {
        match &self.entry(id)?.kind {
            Kind::Open(s) => Some(s.conn.stats()),
            Kind::Dialing(_) => None,
        }
    }

    fn entry(&self, id: ConnId) -> Option<&Entry> {
        self.entries
            .get(id.index())?
            .as_ref()
            .filter(|e| e.id == id)
    }
    fn entry_mut(&mut self, id: ConnId) -> Option<&mut Entry> {
        self.entries
            .get_mut(id.index())?
            .as_mut()
            .filter(|e| e.id == id)
    }
    fn random<const N: usize>(&self) -> Option<[u8; N]> {
        let mut b = [0; N];
        self.rng.fill(&mut b).ok()?;
        Some(b)
    }
    /// Reserve a slot. The entry must be inserted immediately afterwards.
    fn allocate(&mut self) -> Option<ConnId> {
        let tag = u32::from(u16::from_be_bytes(self.random()?)) << 16;
        let index = match self.free.pop() {
            Some(i) => i,
            None if self.entries.len() < self.config.max_sessions => {
                self.entries.push(None);
                self.due.push(self.started);
                (self.entries.len() - 1) as u16
            }
            None => return None,
        };
        Some(ConnId(tag | u32::from(index)))
    }
    fn release(&mut self, id: ConnId) {
        if let Some(slot) = self.entries.get_mut(id.index()) {
            *slot = None;
            self.free.push(id.index() as u16);
        }
    }
    fn remove(&mut self, id: ConnId) -> bool {
        let Some(e) = self.entry(id) else {
            return false;
        };
        let mut announce = true;
        if let Kind::Open(s) = &e.kind
            && let Some(h) = &s.half_open
        {
            // The application never heard of this session.
            announce = false;
            let attempt = h.attempt;
            self.attempts.remove(&attempt);
        }
        self.release(id);
        announce
    }
    fn wake_at(&mut self, id: ConnId, at: Instant) {
        self.due[id.index()] = at;
        self.wake = Some(self.wake.map_or(at, |w| w.min(at)));
    }
    /// Let `poll_transmit` visit a session, which also refreshes its timer.
    #[inline]
    fn touch(&mut self, id: ConnId) {
        if let Some(e) = self.entry_mut(id)
            && !std::mem::replace(&mut e.queued, true)
        {
            self.active.push_back(id);
        }
    }

    /// Start a handshake with the holder of `peer`. Call `poll_transmit` next.
    pub fn connect(&mut self, now: Instant, addr: SocketAddr, peer: PublicKey) -> Option<ConnId> {
        let nonce = self.random()?;
        let id = self.allocate()?;
        let Ok(initiator) = Initiator::new(&self.config.identity, &peer, id.0, nonce) else {
            self.release(id);
            return None;
        };
        self.entries[id.index()] = Some(Entry {
            id,
            addr,
            queued: false,
            kind: Kind::Dialing(Box::new(Dialing {
                initiator,
                peer,
                deadline: now + HANDSHAKE_TIMEOUT,
                retry_at: now + HANDSHAKE_RETRY,
                retry: HANDSHAKE_RETRY,
                cookies: 0,
                due: true,
            })),
        });
        self.touch(id);
        Some(id)
    }

    /// Send a message. For [`Sent::Datagram`] transmit `out` to [`Endpoint::address`].
    #[inline]
    pub fn send(
        &mut self,
        now: Instant,
        id: ConnId,
        channel: u8,
        payload: &[u8],
        out: &mut [u8; MAX_DATAGRAM],
    ) -> Result<(Sent, SocketAddr), SendError> {
        let e = self.entry_mut(id).ok_or(SendError::NotConnected)?;
        let addr = e.addr;
        let Kind::Open(s) = &mut e.kind else {
            return Err(SendError::NotConnected);
        };
        if s.half_open.is_some() {
            return Err(SendError::NotConnected);
        }
        let sent = s.conn.send(now, channel, payload, out)?;
        if sent == Sent::Queued {
            self.touch(id);
        } else {
            let at = s.conn.next_timeout();
            self.wake_at(id, at);
        }
        Ok((sent, addr))
    }

    pub fn address(&self, id: ConnId) -> Option<SocketAddr> {
        self.entry(id).map(|e| e.addr)
    }

    /// End a session. The peer is told once, without retransmission.
    pub fn close(&mut self, id: ConnId, code: u16) {
        let Some(e) = self.entry_mut(id) else { return };
        match &mut e.kind {
            Kind::Open(s) => {
                s.conn.close(code);
                self.touch(id);
            }
            Kind::Dialing(_) => self.end(id, CloseReason::Local),
        }
    }
    fn end(&mut self, id: ConnId, reason: CloseReason) {
        if self.remove(id) {
            self.closed.push((id, reason));
        }
    }

    /// Stop accepting `peer` and end its inbound and outbound sessions.
    pub fn revoke(&mut self, peer: &PublicKey) {
        self.config.allowed_peers.remove(peer);
        let ids: Vec<_> = self
            .entries
            .iter()
            .flatten()
            .filter(|e| e.peer() == peer)
            .map(|e| e.id)
            .collect();
        for id in ids {
            self.end(id, CloseReason::Superseded);
        }
    }

    /// Process one received datagram, decrypting it in place.
    ///
    /// Returns the length of a stateless reply in `out` that must be sent back
    /// to `from`. Call `poll_transmit` until empty afterwards.
    pub fn receive(
        &mut self,
        now: Instant,
        from: SocketAddr,
        datagram: &mut [u8],
        out: &mut [u8; MAX_DATAGRAM],
        mut sink: impl FnMut(Event<'_>),
    ) -> Option<usize> {
        // No reply can reach port 0.
        if datagram.len() > MAX_DATAGRAM || from.port() == 0 {
            return None;
        }
        let kind = *datagram.first()?;
        if kind == PKT_INIT {
            return self.on_init(now, from, datagram, out);
        }
        let id = ConnId(u32::from_be_bytes(datagram.get(1..5)?.try_into().ok()?));
        let e = self.entry_mut(id)?;
        // Only an established inbound session may turn up at another address.
        if e.addr != from && !matches!(&e.kind, Kind::Open(s) if s.inbound && s.half_open.is_none())
        {
            return None;
        }
        match (&mut e.kind, kind) {
            (Kind::Open(s), PKT_DATA) => {
                let before = s.conn.received();
                let plain = s.conn.open(now, datagram)?;
                let newest = s.conn.received() > before;
                if let Some(h) = s.half_open.take() {
                    s.opened = now;
                    let peer = s.peer;
                    self.attempts.remove(&h.attempt);
                    self.limit_peer(&peer);
                    sink(Event::Connected { conn: id, peer });
                }
                let Kind::Open(s) = &mut self.entry_mut(id)?.kind else {
                    return None;
                };
                let result = s.conn.process(now, plain, |channel, payload| {
                    sink(Event::Message {
                        conn: id,
                        channel,
                        payload,
                    });
                });
                if let Err(Fatal(reason)) = result {
                    self.end(id, reason);
                } else {
                    self.track_path(now, id, from, newest);
                    self.touch(id);
                }
                self.report(&mut sink);
            }
            (Kind::Dialing(d), PKT_COOKIE) => {
                if d.cookies < MAX_COOKIES && d.initiator.cookie(datagram) {
                    d.cookies += 1;
                    d.due = true;
                    self.touch(id);
                }
            }
            (Kind::Dialing(d), PKT_RESPONSE) => {
                if d.initiator.response(datagram) {
                    let peer = d.peer;
                    self.established(now, id, peer);
                    if self.entry(id).is_some() {
                        sink(Event::Connected { conn: id, peer });
                    }
                    self.report(&mut sink);
                }
            }
            _ => {}
        }
        None
    }

    /// Follow a peer whose authentic packets come from a new address.
    ///
    /// Anyone who can copy a packet can resend it from a forged source, so the
    /// address must first return a token sent only there. Until then traffic
    /// stays on the old address and each packet earns one small challenge.
    /// Reordered packets from an old address are not `newest` and change nothing.
    fn track_path(&mut self, now: Instant, id: ConnId, from: SocketAddr, newest: bool) {
        let rng = self.rng.clone();
        let Some(Entry {
            addr,
            kind: Kind::Open(s),
            ..
        }) = self.entry_mut(id)
        else {
            return;
        };
        let answer = s.conn.take_path_response();
        if *addr == from {
            return;
        }
        match &mut s.probe {
            Some(p) if p.addr == from => {
                if answer != Some(p.token) {
                    p.due = true;
                    return;
                }
                let new_network = addr.ip() != from.ip();
                *addr = from;
                s.probe = None;
                s.conn.path_changed(now, new_network);
                s.conn.count_migration();
            }
            probe if newest => {
                let mut token = PathToken::default();
                if rng.fill(&mut token).is_ok() {
                    *probe = Some(Probe {
                        addr: from,
                        token,
                        due: true,
                    });
                }
            }
            _ => {}
        }
    }

    /// Tell a dialed session that this host now sends from another address.
    /// The server follows after one round trip. Call `poll_transmit` next.
    pub fn path_changed(&mut self, now: Instant, id: ConnId) {
        if let Some(e) = self.entry_mut(id) {
            match &mut e.kind {
                Kind::Open(s) => s.conn.path_changed(now, true),
                // The cookie names the old address. Start again without it.
                Kind::Dialing(d) => {
                    d.initiator.forget_cookie();
                    d.due = true;
                }
            }
            self.touch(id);
        }
    }
    /// Since when `id` has been waiting for any sign of life after sending
    /// something that calls for a reply.
    pub fn unanswered_since(&self, id: ConnId) -> Option<Instant> {
        match &self.entry(id)?.kind {
            Kind::Open(s) => s.conn.awaiting(),
            Kind::Dialing(_) => None,
        }
    }

    fn tuning(&self) -> Tuning {
        Tuning {
            idle: self.config.idle_timeout,
            keepalive: self.config.keepalive,
        }
    }

    /// Turn a dialing entry into a session and confirm it to the server.
    fn established(&mut self, now: Instant, id: ConnId, peer: PublicKey) {
        let seed = self.random();
        let Some(entry) = self.entries[id.index()].take() else {
            return;
        };
        let keys = match entry.kind {
            Kind::Dialing(d) => d.initiator.finish(),
            Kind::Open(_) => None,
        };
        let (Some(keys), Some(seed)) = (keys, seed) else {
            self.release(id);
            self.closed.push((id, CloseReason::HandshakeTimeout));
            return;
        };
        let mut conn = Connection::new(
            now,
            &keys,
            &self.config.channels,
            self.tuning(),
            u64::from_be_bytes(seed),
        );
        conn.ping();
        self.entries[id.index()] = Some(Entry {
            kind: Kind::Open(Box::new(Session {
                conn,
                peer,
                opened: now,
                half_open: None,
                inbound: false,
                probe: None,
            })),
            ..entry
        });
        self.touch(id);
    }

    fn on_init(
        &mut self,
        now: Instant,
        from: SocketAddr,
        datagram: &[u8],
        out: &mut [u8; MAX_DATAGRAM],
    ) -> Option<usize> {
        if self.config.allowed_peers.is_empty() {
            return None;
        }
        let init = Init::parse(datagram)?;
        let secs = now.saturating_duration_since(self.started).as_secs() as u32;
        if !self.cookies.valid(from, &init, secs) {
            let reply = self.cookies.issue(from, &init, secs);
            out[..COOKIE_REPLY].copy_from_slice(&reply);
            return Some(COOKIE_REPLY);
        }
        // From here on the source address is known to receive our replies.
        let attempt = (from, init.cid, init.nonce);
        if let Some(id) = self.attempts.get(&attempt) {
            if let Kind::Open(s) = &self.entry(*id)?.kind
                && let Some(h) = &s.half_open
            {
                out[..RESPONSE].copy_from_slice(&h.response);
                return Some(RESPONSE);
            }
            return None;
        }
        if self.attempts.len() >= self.config.max_half_open || !self.handshake_allowed(now) {
            return None;
        }
        let responder = init.respond(&self.config.identity)?;
        let peer = responder.peer;
        if !self.config.allowed_peers.contains(&peer) {
            return None;
        }
        let seed = u64::from_be_bytes(self.random()?);
        let id = self.allocate()?;
        let Some((response, keys)) = responder.accept(id.0) else {
            self.release(id);
            return None;
        };
        let conn = Connection::new(now, &keys, &self.config.channels, self.tuning(), seed);
        self.entries[id.index()] = Some(Entry {
            id,
            addr: from,
            queued: false,
            kind: Kind::Open(Box::new(Session {
                conn,
                peer,
                opened: now,
                half_open: Some(HalfOpen { attempt, response }),
                inbound: true,
                probe: None,
            })),
        });
        self.attempts.insert(attempt, id);
        self.wake_at(id, now + HANDSHAKE_TIMEOUT);
        out[..RESPONSE].copy_from_slice(&response);
        Some(RESPONSE)
    }

    fn handshake_allowed(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.credit_at) >= Duration::from_secs(1) {
            self.credit_at = now;
            self.handshake_credit = self.config.handshakes_per_second;
        }
        let allowed = self.handshake_credit > 0;
        self.handshake_credit = self.handshake_credit.saturating_sub(1);
        allowed
    }

    /// A newly confirmed session replaces the oldest ones above the per-peer cap.
    fn limit_peer(&mut self, peer: &PublicKey) {
        let mut open: Vec<_> = self
            .entries
            .iter()
            .flatten()
            .filter_map(|e| match &e.kind {
                Kind::Open(s) if s.peer == *peer && s.half_open.is_none() => Some((s.opened, e.id)),
                _ => None,
            })
            .collect();
        open.sort_by_key(|(at, _)| *at);
        let excess = open
            .len()
            .saturating_sub(self.config.max_sessions_per_peer.max(1));
        for (_, id) in &open[..excess] {
            self.end(*id, CloseReason::Superseded);
        }
    }

    fn report(&mut self, sink: &mut impl FnMut(Event<'_>)) {
        for (conn, reason) in self.closed.drain(..) {
            sink(Event::Closed { conn, reason });
        }
    }

    /// Next datagram due, with its length in `out`. Call until `None`.
    pub fn poll_transmit(
        &mut self,
        now: Instant,
        out: &mut [u8; MAX_DATAGRAM],
    ) -> Option<(usize, SocketAddr)> {
        while let Some(id) = self.active.pop_front() {
            let Some(e) = self.entry_mut(id) else {
                continue;
            };
            e.queued = false;
            let addr = e.addr;
            let sent = match &mut e.kind {
                Kind::Dialing(d) if d.due => {
                    d.due = false;
                    out.copy_from_slice(&d.initiator.packet[..]);
                    Some(MAX_DATAGRAM)
                }
                Kind::Open(s) if s.half_open.is_none() => {
                    if let Some(p) = s.probe.as_mut().filter(|p| p.due) {
                        p.due = false;
                        let (token, to) = (p.token, p.addr);
                        let sent = s.conn.path_frame(now, F_PATH_CHALLENGE, &token, out);
                        self.touch(id);
                        if let Some(n) = sent {
                            return Some((n, to));
                        }
                        continue;
                    }
                    let closing = s.conn.closing();
                    let n = s.conn.poll_transmit(now, out);
                    if closing {
                        self.end(id, CloseReason::Local);
                    }
                    n
                }
                _ => None,
            };
            if let Some(n) = sent {
                self.touch(id);
                return Some((n, addr));
            }
            if let Some(e) = self.entry(id) {
                let at = e.next_timeout();
                self.wake_at(id, at);
            }
        }
        None
    }

    /// Call [`Endpoint::on_timeout`] at or after this time.
    /// Valid once `poll_transmit` has returned `None`.
    pub fn next_timeout(&self) -> Option<Instant> {
        // A session that ended outside a callback is reported at once.
        (!self.closed.is_empty())
            .then_some(self.started)
            .or(self.wake)
    }

    /// Run expired timers. Call `poll_transmit` until empty afterwards.
    pub fn on_timeout(&mut self, now: Instant, mut sink: impl FnMut(Event<'_>)) {
        if self.wake.is_some_and(|w| w <= now) {
            self.wake = None;
            for i in 0..self.entries.len() {
                if self.due[i] > now {
                    // Free slots only cause a needless wake-up.
                    self.wake = Some(self.wake.map_or(self.due[i], |w| w.min(self.due[i])));
                    continue;
                }
                let Some(e) = &mut self.entries[i] else {
                    continue;
                };
                let (id, at) = (e.id, e.next_timeout());
                if at > now {
                    self.wake_at(id, at);
                    continue;
                }
                match e.on_timeout(now) {
                    Ok(()) => self.touch(id),
                    Err(Fatal(reason)) => self.end(id, reason),
                }
            }
        }
        self.report(&mut sink);
    }
}

impl Entry {
    fn peer(&self) -> &PublicKey {
        match &self.kind {
            Kind::Dialing(d) => &d.peer,
            Kind::Open(s) => &s.peer,
        }
    }
    fn next_timeout(&self) -> Instant {
        match &self.kind {
            Kind::Dialing(d) => d.deadline.min(d.retry_at),
            Kind::Open(s) if s.half_open.is_some() => s.opened + HANDSHAKE_TIMEOUT,
            Kind::Open(s) => s.conn.next_timeout(),
        }
    }
    fn on_timeout(&mut self, now: Instant) -> Result<(), Fatal> {
        const LATE: Fatal = Fatal(CloseReason::HandshakeTimeout);
        match &mut self.kind {
            Kind::Dialing(d) if d.deadline <= now => Err(LATE),
            Kind::Dialing(d) => {
                d.due = true;
                d.retry *= 2;
                d.retry_at = now + d.retry;
                Ok(())
            }
            Kind::Open(s) if s.half_open.is_some() => Err(LATE),
            Kind::Open(s) => s.conn.on_timeout(now),
        }
    }
}
