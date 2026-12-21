//! One established session: packet assembly, acknowledgements and timers.
use crate::{
    channel::{Channel, ChannelConfig, Mode},
    crypto::{Opener, Sealer},
    handshake::Keys,
    recovery::{Fate, MAX_ACK_DELAY, Recovery, Segments},
    replay::Window,
    wire::*,
};
use std::time::{Duration, Instant};

/// Acknowledge at least once per this many ack-eliciting packets.
const ACK_EVERY: u32 = 8;
const NO_CHANNEL: u8 = u8::MAX;
/// Reserved so a slot index always differs from `NO_CHANNEL`.
pub(crate) const MAX_CHANNELS: usize = 255;

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// Closed by the local application.
    Local,
    /// The peer closed the session with this application code.
    Peer(u16),
    /// Nothing authentic arrived within the idle timeout.
    Idle,
    /// The handshake did not finish in time.
    HandshakeTimeout,
    /// An authenticated peer broke the protocol.
    Protocol,
    /// Replaced by a newer session from the same peer key, or its key was revoked.
    Superseded,
}

/// What happened to a message passed to `send`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// A datagram of this length was written and should be transmitted now.
    Datagram(usize),
    /// Queued. Call `poll_transmit` until it returns `None`.
    Queued,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// No such session, or its handshake is unfinished.
    NotConnected,
    UnknownChannel,
    TooLarge,
    /// The reliable queue is full. Retry after acknowledgements arrive.
    Full,
}
impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotConnected => "session is not established",
            Self::UnknownChannel => "channel is not configured",
            Self::TooLarge => "message exceeds the channel limit",
            Self::Full => "reliable queue is full",
        })
    }
}
impl std::error::Error for SendError {}

/// Counters for one session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stats {
    pub packets_sent: u64,
    pub packets_received: u64,
    /// Packets that failed authentication.
    pub forged: u64,
    /// Duplicates and packets older than the replay window.
    pub replayed: u64,
    pub packets_lost: u64,
    /// Unreliable messages dropped locally by replacement, age or queue limits.
    pub messages_dropped: u64,
    pub smoothed_rtt: Option<Duration>,
    pub congestion_window: u64,
    pub bytes_in_flight: u64,
    /// Times the peer proved a new address.
    pub migrations: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Tuning {
    pub idle: Duration,
    pub keepalive: Option<Duration>,
}

/// The session must end with this reason.
#[derive(Debug)]
pub(crate) struct Fatal(pub CloseReason);

pub(crate) struct Connection {
    remote_cid: u32,
    sealer: Sealer,
    opener: Opener,
    window: Window,
    recovery: Recovery,
    tuning: Tuning,

    /// Sorted by priority. `lookup` maps channel ids to indices.
    channels: Vec<Channel>,
    lookup: [u8; 256],
    /// Some channel may have a frame to send. Conservative, never falsely clear.
    backlog: bool,

    unacked: u32,
    /// An acknowledgement is owed by this time. `None` when nothing is owed.
    ack_by: Option<Instant>,
    /// The latest packet arrived out of sequence.
    hurry: bool,
    newest_at: Instant,
    last_received: Instant,
    last_sent: Instant,
    ping: bool,
    /// First ack-eliciting transmission since anything authentic arrived.
    awaiting: Option<Instant>,
    path_challenge: Option<PathToken>,
    path_response: Option<PathToken>,
    closing: Option<u16>,

    skip_at: u64,
    rng: u64,
    stats: Stats,
}

impl Connection {
    pub fn new(
        now: Instant,
        keys: &Keys,
        channels: &[ChannelConfig],
        tuning: Tuning,
        seed: u64,
    ) -> Self {
        let mut channels: Vec<_> = channels.iter().cloned().map(Channel::new).collect();
        channels.sort_by_key(|c| c.cfg.priority);
        let mut lookup = [NO_CHANNEL; 256];
        for (i, c) in channels.iter().enumerate() {
            lookup[c.cfg.id as usize] = i as u8;
        }
        let mut this = Self {
            remote_cid: keys.remote_cid,
            sealer: Sealer::new(&keys.send, &keys.transcript, now),
            opener: Opener::new(&keys.recv, &keys.transcript),
            window: Window::default(),
            recovery: Recovery::new(now),
            tuning,
            channels,
            lookup,
            backlog: false,
            unacked: 0,
            ack_by: None,
            hurry: false,
            newest_at: now,
            last_received: now,
            last_sent: now,
            ping: false,
            awaiting: None,
            path_challenge: None,
            path_response: None,
            closing: None,
            skip_at: 0,
            rng: seed,
            stats: Stats::default(),
        };
        this.schedule_skip();
        this
    }

    pub fn stats(&self) -> Stats {
        Stats {
            packets_lost: self.recovery.lost,
            messages_dropped: self.channels.iter().map(|c| c.dropped).sum(),
            smoothed_rtt: self.recovery.rtt(),
            congestion_window: self.recovery.window(),
            bytes_in_flight: self.recovery.in_flight(),
            ..self.stats
        }
    }
    /// Solicit an acknowledgement with the next transmission.
    pub fn ping(&mut self) {
        self.ping = true;
    }
    pub fn close(&mut self, code: u16) {
        self.closing = Some(code);
    }
    pub fn closing(&self) -> bool {
        self.closing.is_some()
    }

    fn schedule_skip(&mut self) {
        // SplitMix64 over an OS-provided seed that never leaves this host.
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        self.skip_at = self.sealer.next_pn() + 256 + (z ^ (z >> 31)) % 2048;
    }

    // ---- sending ----

    /// Send with no queueing when nothing stands in the way, else queue.
    #[inline]
    pub fn send(
        &mut self,
        now: Instant,
        channel: u8,
        payload: &[u8],
        out: &mut [u8; MAX_DATAGRAM],
    ) -> Result<Sent, SendError> {
        if self.closing() {
            return Err(SendError::NotConnected);
        }
        let i = self.lookup[channel as usize];
        let c = self
            .channels
            .get_mut(i as usize)
            .ok_or(SendError::UnknownChannel)?;
        if payload.len() > c.cfg.max_message {
            return Err(SendError::TooLarge);
        }
        let direct = !self.backlog
            && payload.len() <= MAX_FRAGMENT
            && c.idle()
            && self.recovery.can_send(now);
        if !direct {
            if !c.enqueue(now, payload) {
                return Err(SendError::Full);
            }
            self.backlog = true;
            return Ok(Sent::Queued);
        }
        let mut segments = Segments::default();
        let seq = if c.cfg.mode == Mode::Reliable {
            let number = c.direct_reliable(payload).ok_or(SendError::Full)?;
            segments.push((i, number));
            number
        } else {
            c.direct()
        };
        let frame = Data {
            mode: c.cfg.mode as u8,
            channel,
            seq,
            fragment: None,
            more: false,
            payload,
        };
        let mut w = Writer {
            buf: out,
            at: HEADER,
        };
        self.write_ack(now, &mut w);
        frame.write(&mut w, false);
        let end = w.at;
        self.finish(now, out, end, Some(segments))
            .map(Sent::Datagram)
            .ok_or(SendError::NotConnected)
    }

    fn write_ack(&mut self, now: Instant, w: &mut Writer<'_>) {
        if self.ack_by.is_none() {
            return;
        }
        let (words, len) = self.window.ack();
        let delay = now.saturating_duration_since(self.newest_at).as_micros();
        w.put(&[F_ACK]);
        w.put(&(self.window.next().wrapping_sub(1) as u32).to_be_bytes());
        w.put(&u32::try_from(delay).unwrap_or(u32::MAX).to_be_bytes());
        w.put(&[len as u8]);
        for word in &words[..len] {
            w.put(&word.to_be_bytes());
        }
        self.ack_by = None;
        self.unacked = 0;
    }

    /// Seal the packet. `tracked` marks it ack-eliciting.
    fn finish(
        &mut self,
        now: Instant,
        out: &mut [u8; MAX_DATAGRAM],
        end: usize,
        tracked: Option<Segments>,
    ) -> Option<usize> {
        if self.sealer.next_pn() >= self.skip_at {
            self.recovery.skipped = Some(self.sealer.skip());
            self.schedule_skip();
        }
        let Some((pn, len)) = self.sealer.seal(now, self.remote_cid, out, end) else {
            self.closing = Some(0);
            return None;
        };
        if let Some(segments) = tracked {
            self.recovery.on_sent(now, pn, len, segments);
            self.awaiting.get_or_insert(now);
        }
        self.last_sent = now;
        self.stats.packets_sent += 1;
        Some(len)
    }

    /// Produce the next due datagram, or `None` when nothing may leave now.
    pub fn poll_transmit(&mut self, now: Instant, out: &mut [u8; MAX_DATAGRAM]) -> Option<usize> {
        let ack_due = self.ack_by.is_some_and(|t| t <= now);
        let probe = self.recovery.can_probe();
        if !(self.backlog || ack_due || probe || self.ping || self.closing())
            && self.path_challenge.is_none()
        {
            return None;
        }
        let mut w = Writer {
            buf: out,
            at: HEADER,
        };
        if let Some(code) = self.closing {
            w.put(&[F_CLOSE]);
            w.put(&code.to_be_bytes());
            let end = w.at;
            return self.finish(now, out, end, None);
        }
        if let Some(token) = self.path_challenge.take() {
            return self.path_frame(now, F_PATH_RESPONSE, &token, out);
        }
        let mut segments = Segments::default();
        let mut eliciting = false;
        if self.backlog && (probe || self.recovery.can_send(now)) {
            self.write_ack(now, &mut w);
            let mut left = false;
            'fill: for (i, c) in self.channels.iter_mut().enumerate() {
                loop {
                    if segments.full() {
                        left = true;
                        break 'fill;
                    }
                    let result = c.next_frame(now, |d| {
                        let fits = d.header_len(true) + d.payload.len() <= w.room();
                        if fits {
                            d.write(&mut w, true);
                        }
                        fits
                    });
                    match result {
                        None => break,
                        Some((false, _)) => {
                            left = true;
                            break;
                        }
                        Some((true, number)) => {
                            eliciting = true;
                            if let Some(n) = number {
                                segments.push((i as u8, n));
                            }
                        }
                    }
                }
            }
            self.backlog = left;
        } else if ack_due {
            self.write_ack(now, &mut w);
        }
        if !eliciting && (probe || self.ping) {
            self.write_ack(now, &mut w);
            w.put(&[F_PING]);
            eliciting = true;
        }
        if eliciting {
            self.ping = false;
        }
        let end = w.at;
        if end == HEADER {
            return None;
        }
        self.finish(now, out, end, eliciting.then_some(segments))
    }

    // ---- address changes ----

    /// A packet with one path frame. It is neither tracked nor congestion
    /// controlled: the peer keeps retrying until an acknowledgement arrives.
    pub fn path_frame(
        &mut self,
        now: Instant,
        kind: u8,
        token: &PathToken,
        out: &mut [u8; MAX_DATAGRAM],
    ) -> Option<usize> {
        let mut w = Writer {
            buf: out,
            at: HEADER,
        };
        w.put(&[kind]);
        w.put(token);
        let end = w.at;
        self.finish(now, out, end, None)
    }
    /// The token of a path response in the packet processed last.
    pub fn take_path_response(&mut self) -> Option<PathToken> {
        self.path_response.take()
    }
    /// One past the highest packet number received.
    pub fn received(&self) -> u64 {
        self.window.next()
    }
    /// Since when the peer has owed a reply.
    pub fn awaiting(&self) -> Option<Instant> {
        self.awaiting
    }
    /// Continue on another path: resend what was in flight, and tell the peer at
    /// once what arrived, since earlier acknowledgements may be lost too.
    pub fn path_changed(&mut self, now: Instant, new_network: bool) {
        let channels = &mut self.channels;
        self.recovery.on_path_change(now, new_network, |(c, n)| {
            channels[c as usize].mark_lost(n);
        });
        self.backlog |= self.channels.iter().any(|c| c.waiting_to_send());
        if self.window.next() > 0 {
            self.ack_by = Some(now);
        }
        self.ping = true;
    }
    pub fn count_migration(&mut self) {
        self.stats.migrations += 1;
    }

    // ---- receiving ----

    /// Authenticate a packet. No state changes unless this succeeds.
    #[inline]
    pub fn open<'a>(&mut self, now: Instant, packet: &'a mut [u8]) -> Option<&'a [u8]> {
        let low = packet.get(5..HEADER)?.try_into().ok()?;
        let next = self.window.next();
        let pn = expand(u32::from_be_bytes(low), next)?;
        if !self.window.fresh(pn) {
            self.stats.replayed += 1;
            return None;
        }
        let Some(plain) = self.opener.open(now, pn, packet) else {
            self.stats.forged += 1;
            return None;
        };
        self.window.commit(pn);
        self.last_received = now;
        self.awaiting = None;
        self.stats.packets_received += 1;
        if pn >= next {
            self.newest_at = now;
        }
        // Report gaps and reordering at once so the sender can repair quickly.
        self.hurry = pn != next;
        Some(plain)
    }

    /// Act on the frames of an authenticated packet.
    pub fn process(
        &mut self,
        now: Instant,
        plain: &[u8],
        mut deliver: impl FnMut(u8, &[u8]),
    ) -> Result<(), Fatal> {
        const BROKEN: Fatal = Fatal(CloseReason::Protocol);
        let mut r = Reader(plain);
        let mut eliciting = false;
        while !r.0.is_empty() {
            match read_frame(&mut r).ok_or(BROKEN)? {
                Frame::Ping => eliciting = true,
                Frame::PathChallenge(token) => self.path_challenge = Some(token),
                Frame::PathResponse(token) => self.path_response = Some(token),
                Frame::Close(code) => return Err(Fatal(CloseReason::Peer(code))),
                Frame::Ack(ack) => {
                    self.on_ack(now, &ack).map_err(|_| BROKEN)?;
                }
                Frame::Data(d) => {
                    eliciting = true;
                    let i = self.lookup[d.channel as usize] as usize;
                    let c = self.channels.get_mut(i).ok_or(BROKEN)?;
                    c.receive(&d, |m| deliver(d.channel, m))
                        .map_err(|_| BROKEN)?;
                }
            }
        }
        if eliciting {
            self.unacked += 1;
            let by = if self.hurry || self.unacked >= ACK_EVERY {
                now
            } else {
                now + MAX_ACK_DELAY
            };
            self.ack_by = Some(self.ack_by.map_or(by, |t| t.min(by)));
        }
        Ok(())
    }

    fn on_ack(&mut self, now: Instant, ack: &Ack) -> Result<(), crate::recovery::BogusAck> {
        let next = self.sealer.next_pn();
        let channels = &mut self.channels;
        self.recovery
            .on_ack(now, next, ack, |(c, n), fate| match fate {
                Fate::Acked => channels[c as usize].acked(n),
                Fate::Lost => channels[c as usize].mark_lost(n),
            })?;
        // Either may have unblocked a reliable channel.
        self.backlog |= self.channels.iter().any(|c| c.waiting_to_send());
        Ok(())
    }

    // ---- timers ----

    pub fn next_timeout(&self) -> Instant {
        let mut at = self.last_received + self.tuning.idle;
        let mut consider = |t: Option<Instant>| {
            if let Some(t) = t {
                at = at.min(t);
            }
        };
        consider(self.ack_by);
        consider(self.recovery.deadline());
        consider(self.opener.expiry());
        consider(self.tuning.keepalive.map(|k| self.last_sent + k));
        if self.backlog {
            consider(self.recovery.pacing_deadline());
        }
        at
    }

    pub fn on_timeout(&mut self, now: Instant) -> Result<(), Fatal> {
        if now.saturating_duration_since(self.last_received) >= self.tuning.idle {
            return Err(Fatal(CloseReason::Idle));
        }
        self.opener.expire(now);
        let channels = &mut self.channels;
        let mut any = false;
        self.recovery.on_timeout(now, |(c, n)| {
            channels[c as usize].mark_lost(n);
            any = true;
        });
        self.backlog |= any;
        if self
            .tuning
            .keepalive
            .is_some_and(|k| now.saturating_duration_since(self.last_sent) >= k)
        {
            self.ping = true;
        }
        Ok(())
    }
}
