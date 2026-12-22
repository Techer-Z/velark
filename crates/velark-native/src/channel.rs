//! Per-channel settings, reliable ordering, and dispatch by delivery mode.
use crate::{
    repair::{Capacity, Path},
    time::{Duration, Instant},
    unreliable::{Inbox, MAX_COPIED, Outbox},
    wire::{Data, MAX_FRAGMENT, expand},
};
use std::collections::VecDeque;

/// Largest accepted `max_message`.
pub(crate) const MAX_MESSAGE: usize = 1024 * MAX_FRAGMENT;
pub(crate) const MAX_RELIABLE_WINDOW: usize = 512;
/// Recent segments considered when filling spare room with copies.
const COPY_SCAN: usize = 24;
/// Target for getting a reliable message through, beyond the one-way delay.
const PROMPT: Duration = Duration::from_millis(50);
const SPARE_BUFFERS: usize = 32;

/// How a channel delivers messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    /// Each message arrives at most once, in any order.
    Unordered = 1,
    /// Older messages are discarded, both while queued and on arrival.
    Latest = 2,
    /// Every message arrives once and in order, or the connection fails.
    Reliable = 3,
}

/// Both peers must configure the same channels. Undeclared channels are refused.
#[derive(Clone, Debug)]
pub struct ChannelConfig {
    pub id: u8,
    pub mode: Mode,
    /// Lower values leave first when several channels are waiting.
    pub priority: u8,
    /// Largest message in bytes, at most 1024 fragments.
    pub max_message: usize,
    /// Bytes that may wait locally. An unordered channel drops its oldest
    /// message to stay within this. A reliable channel reports [`crate::SendError::Full`].
    pub queue_bytes: usize,
    /// Useful lifetime of an unreliable message. It is dropped after waiting this
    /// long locally, and not repaired if the repair would arrive later than this.
    pub max_age: Option<std::time::Duration>,
    /// Reliable segments that may be unacknowledged, at most 512.
    pub window: usize,
    /// Take a message that arrives with the handshake, and send one that way. See
    /// [`crate::Endpoint::connect_early`]. Off by default.
    pub early: bool,
    /// Protect messages against loss: retransmit unreliable ones while they are
    /// useful and add parity or copies when the path needs it.
    pub repair: bool,
}
impl ChannelConfig {
    fn new(id: u8, mode: Mode) -> Self {
        Self {
            id,
            mode,
            priority: 128,
            max_message: 64 * 1024,
            queue_bytes: 256 * 1024,
            max_age: None,
            window: 128,
            early: false,
            repair: true,
        }
    }
    pub fn unordered(id: u8) -> Self {
        Self::new(id, Mode::Unordered)
    }
    pub fn latest(id: u8) -> Self {
        Self::new(id, Mode::Latest)
    }
    pub fn reliable(id: u8) -> Self {
        Self::new(id, Mode::Reliable)
    }
    pub fn priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }
    pub fn max_message(mut self, bytes: usize) -> Self {
        self.max_message = bytes;
        self
    }
    pub fn queue_bytes(mut self, bytes: usize) -> Self {
        self.queue_bytes = bytes;
        self
    }
    pub fn max_age(mut self, age: std::time::Duration) -> Self {
        self.max_age = Some(age);
        self
    }
    pub fn window(mut self, segments: usize) -> Self {
        self.window = segments;
        self
    }

    /// Turn protection against loss off or on. It is on by default.
    pub fn repair(mut self, on: bool) -> Self {
        self.repair = on;
        self
    }

    /// Allow messages that travel with the handshake. They are not forward secret.
    pub fn early(mut self, on: bool) -> Self {
        self.early = on;
        self
    }

    pub(crate) fn valid(&self) -> bool {
        (1..=MAX_MESSAGE).contains(&self.max_message)
            && self.queue_bytes >= self.max_message
            && (self.mode != Mode::Reliable || (1..=MAX_RELIABLE_WINDOW).contains(&self.window))
    }
    /// Upper bound on payload bytes a peer can make this channel hold.
    pub(crate) fn receive_memory(&self) -> usize {
        let whole = self.max_message.div_ceil(MAX_FRAGMENT) * MAX_FRAGMENT;
        match self.mode {
            Mode::Unordered | Mode::Latest => Inbox::budget(self),
            Mode::Reliable => self.window * MAX_FRAGMENT + whole,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Unsent,
    Sent,
    Lost,
    Acked,
}
struct Outgoing {
    state: State,
    more: bool,
    sends: u8,
    last_sent: Instant,
    data: Vec<u8>,
}

#[derive(Default)]
struct Incoming {
    present: bool,
    more: bool,
    data: Vec<u8>,
}

/// The peer broke a rule that a correct implementation cannot break.
#[derive(Debug)]
pub(crate) struct Violation;

/// A frame that was written and must be tracked until its packet is settled.
#[derive(Clone, Copy)]
pub(crate) struct Written {
    pub number: u32,
    pub unit: u16,
    /// Parity or an extra copy, which the redundancy budget pays for.
    pub redundant: bool,
}

pub(crate) struct Channel {
    pub cfg: ChannelConfig,
    pub outbox: Outbox,
    pub inbox: Inbox,

    // Reliable, sending. `out[0]` is segment `base`.
    spare: Vec<Vec<u8>>,
    queued: usize,
    base: u64,
    out: VecDeque<Outgoing>,
    /// Index into `out` of the first segment never sent.
    fresh: usize,
    lost: usize,
    copies: u8,
    spacing: Duration,

    // Reliable, receiving.
    expected: u64,
    held: Vec<Incoming>,
    waiting: usize,
    whole: Vec<u8>,
}

impl Channel {
    pub fn new(cfg: ChannelConfig) -> Self {
        Self {
            outbox: Outbox::new(&cfg),
            inbox: Inbox::new(&cfg),
            spare: Vec::new(),
            queued: 0,
            base: 0,
            out: VecDeque::new(),
            fresh: 0,
            lost: 0,
            copies: 0,
            spacing: Duration::ZERO,
            expected: 0,
            held: Vec::new(),
            waiting: 0,
            whole: Vec::new(),
            cfg,
        }
    }
    fn reliable(&self) -> bool {
        self.cfg.mode == Mode::Reliable
    }

    fn store(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut v = self.spare.pop().unwrap_or_default();
        v.clear();
        v.extend_from_slice(bytes);
        v
    }
    fn recycle(&mut self, v: Vec<u8>) {
        if self.spare.len() < SPARE_BUFFERS {
            self.spare.push(v);
        }
    }

    // ---- sending ----

    /// Plan repairs for changed path conditions.
    pub fn adapt(&mut self, path: &Path) {
        if !self.reliable() {
            self.outbox.adapt(path);
        } else if self.cfg.repair {
            // Retransmission always succeeds in the end. Copies only save time.
            let soon = path.one_way() + PROMPT;
            self.copies = path.copies(soon);
            self.spacing = path.spacing(soon, self.copies);
        }
    }

    /// Nothing is waiting, so a new message may go straight into a packet.
    #[inline(always)]
    pub fn idle(&self) -> bool {
        if self.reliable() {
            self.lost == 0 && self.fresh == self.out.len() && self.out.len() < self.cfg.window
        } else {
            self.outbox.idle()
        }
    }
    pub fn waiting_to_send(&self) -> bool {
        if self.reliable() {
            self.lost > 0 || self.fresh < self.out.len().min(self.cfg.window)
        } else {
            self.outbox.waiting()
        }
    }

    /// Record an unfragmented message that is being sent right now and return its
    /// number. `None` means a reliable channel reached its byte limit.
    #[inline(always)]
    pub fn direct(&mut self, now: Instant, payload: &[u8]) {
        if !self.reliable() {
            return self.outbox.direct(now, payload);
        }
        let data = self.store(payload);
        self.queued += payload.len();
        self.out.push_back(Outgoing {
            state: State::Sent,
            more: false,
            sends: 1,
            last_sent: now,
            data,
        });
        self.fresh = self.out.len();
    }
    /// The number `direct` will give to a message, unless there is no room for it.
    #[inline(always)]
    pub fn next_number(&self, len: usize) -> Option<u32> {
        if !self.reliable() {
            return Some(self.outbox.next_number());
        }
        let fits = self.queued + len <= self.cfg.queue_bytes;
        fits.then_some((self.base + self.out.len() as u64) as u32)
    }

    /// Returns false if a reliable queue has no room.
    pub fn enqueue(&mut self, now: Instant, payload: &[u8]) -> bool {
        if !self.reliable() {
            self.outbox.enqueue(now, payload);
            return true;
        }
        let count = payload.len().div_ceil(MAX_FRAGMENT).max(1);
        // Empty and tiny messages still cost a segment, so bound the count too.
        if self.queued + payload.len() > self.cfg.queue_bytes
            || self.out.len() + count > self.cfg.window.max(count) + MAX_RELIABLE_WINDOW * 8
        {
            return false;
        }
        self.queued += payload.len();
        for i in 0..count {
            let end = payload.len().min((i + 1) * MAX_FRAGMENT);
            let data = self.store(&payload[i * MAX_FRAGMENT..end]);
            self.out.push_back(Outgoing {
                state: State::Unsent,
                more: i + 1 < count,
                sends: 0,
                last_sent: now,
                data,
            });
        }
        true
    }

    /// Offer the next frame to `write`, which returns false if it does not fit.
    /// `None` means nothing can be sent, `Some(None)` that the frame did not fit.
    pub fn next_frame(
        &mut self,
        now: Instant,
        capacity: &Capacity,
        allow_parity: bool,
        write: impl FnOnce(&Data<'_>) -> bool,
    ) -> Option<Option<Written>> {
        if !self.reliable() {
            return self.outbox.next_frame(now, capacity, allow_parity, write);
        }
        let i = if self.lost > 0 {
            self.out.iter().position(|s| s.state == State::Lost)?
        } else if self.fresh < self.out.len().min(self.cfg.window) {
            self.fresh
        } else {
            return None;
        };
        Some(self.write_segment(now, i, false, write))
    }
    fn write_segment(
        &mut self,
        now: Instant,
        i: usize,
        redundant: bool,
        write: impl FnOnce(&Data<'_>) -> bool,
    ) -> Option<Written> {
        let seg = &mut self.out[i];
        let number = (self.base + i as u64) as u32;
        let wrote = write(&Data {
            mode: Mode::Reliable as u8,
            channel: self.cfg.id,
            seq: number,
            shard: None,
            more: seg.more,
            payload: &seg.data,
        });
        if !wrote {
            return None;
        }
        match seg.state {
            State::Lost => self.lost -= 1,
            State::Unsent => self.fresh += 1,
            _ => {}
        }
        seg.state = State::Sent;
        seg.sends = seg.sends.saturating_add(1);
        seg.last_sent = now;
        Some(Written {
            number,
            unit: 0,
            redundant,
        })
    }

    pub fn wants_copies(&self) -> bool {
        self.outbox.wants_copies() || (self.copies > 0 && !self.out.is_empty())
    }
    /// Offer one more copy of a small message that is not acknowledged yet.
    pub fn next_copy(
        &mut self,
        now: Instant,
        write: impl FnOnce(&Data<'_>) -> bool,
    ) -> Option<Written> {
        if !self.reliable() {
            return self.outbox.next_copy(now, write);
        }
        let i = (0..self.fresh).rev().take(COPY_SCAN).find(|&i| {
            let s = &self.out[i];
            s.state == State::Sent
                && s.data.len() <= MAX_COPIED
                && s.sends <= self.copies
                && s.last_sent < now
                && now.saturating_duration_since(s.last_sent) >= self.spacing
        })?;
        self.write_segment(now, i, true, write)
    }

    /// Where a segment sits in `out`, unless it was acknowledged already.
    fn position(&self, number: u32) -> Option<usize> {
        let i = number.wrapping_sub(self.base as u32) as usize;
        (i < self.out.len()).then_some(i)
    }
    /// The peer has this frame. Returns true if that made room to send more.
    #[inline(always)]
    pub fn acked(&mut self, number: u32, unit: u16) -> bool {
        if !self.reliable() {
            self.outbox.acked(number, unit);
            return false;
        }
        let Some(i) = self.position(number) else {
            return false;
        };
        let seg = &mut self.out[i];
        if seg.state == State::Lost {
            self.lost -= 1;
        }
        seg.state = State::Acked;
        while self.out.front().is_some_and(|s| s.state == State::Acked) {
            if let Some(done) = self.out.pop_front() {
                self.queued -= done.data.len();
                self.recycle(done.data);
                self.base += 1;
                self.fresh -= 1;
            }
        }
        self.waiting_to_send()
    }
    /// Copies of small messages are wanted once there is something to copy.
    pub fn copying(&self) -> bool {
        self.copies > 0 || self.outbox.copying()
    }
    /// A packet with this frame is gone, or is suspected to be. Returns true if the
    /// frame will be sent again.
    pub fn lost(&mut self, number: u32, unit: u16) -> bool {
        if !self.reliable() {
            return self.outbox.lost(number, unit);
        }
        let Some(i) = self.position(number) else {
            return false;
        };
        let seg = &mut self.out[i];
        if seg.state != State::Sent {
            return false;
        }
        seg.state = State::Lost;
        self.lost += 1;
        true
    }

    // ---- receiving ----

    /// Accept an authenticated frame and hand complete messages to `deliver`.
    #[inline(always)]
    pub fn receive(&mut self, d: &Data<'_>, deliver: impl FnMut(&[u8])) -> Result<(), Violation> {
        if d.mode != self.cfg.mode as u8 {
            return Err(Violation);
        }
        if self.reliable() {
            self.receive_reliable(d, deliver)
        } else {
            self.inbox.receive(d, deliver)
        }
    }

    fn receive_reliable(
        &mut self,
        d: &Data<'_>,
        mut deliver: impl FnMut(&[u8]),
    ) -> Result<(), Violation> {
        let Some(seq) = expand(d.seq, self.expected) else {
            return Ok(());
        };
        let Some(ahead) = seq.checked_sub(self.expected) else {
            return Ok(());
        };
        let window = self.cfg.window;
        if ahead >= window as u64 {
            return Err(Violation);
        }
        if ahead > 0 {
            if self.held.is_empty() {
                self.held.resize_with(window, Incoming::default);
            }
            let slot = &mut self.held[(seq % window as u64) as usize];
            if !slot.present {
                slot.present = true;
                slot.more = d.more;
                slot.data.clear();
                slot.data.extend_from_slice(d.payload);
                self.waiting += 1;
            }
            return Ok(());
        }
        let max = self.cfg.max_message;
        join(&mut self.whole, max, d.payload, d.more, &mut deliver)?;
        self.expected += 1;
        while self.waiting > 0 {
            let slot = &mut self.held[(self.expected % window as u64) as usize];
            if !slot.present {
                break;
            }
            slot.present = false;
            self.waiting -= 1;
            self.expected += 1;
            join(&mut self.whole, max, &slot.data, slot.more, &mut deliver)?;
        }
        Ok(())
    }
}

/// Append an in-order segment and deliver the message if it is complete.
fn join(
    whole: &mut Vec<u8>,
    max: usize,
    segment: &[u8],
    more: bool,
    deliver: &mut impl FnMut(&[u8]),
) -> Result<(), Violation> {
    if whole.len() + segment.len() > max || (more && segment.is_empty()) {
        return Err(Violation);
    }
    if whole.is_empty() && !more {
        deliver(segment);
        return Ok(());
    }
    whole.extend_from_slice(segment);
    if !more {
        deliver(whole);
        whole.clear();
    }
    Ok(())
}
