//! Per-channel queues, fragmentation, reassembly and reliable ordering.
use crate::wire::{Data, MAX_FRAGMENT, expand};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Largest accepted `max_message`.
pub(crate) const MAX_MESSAGE: usize = 1024 * MAX_FRAGMENT;
pub(crate) const MAX_RELIABLE_WINDOW: usize = 512;
/// Unordered messages that may be reassembled at the same time.
const PARTIALS: usize = 4;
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
    /// Drop unreliable messages that waited locally for this long.
    pub max_age: Option<Duration>,
    /// Reliable segments that may be unacknowledged, at most 512.
    pub window: usize,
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
    pub fn max_age(mut self, age: Duration) -> Self {
        self.max_age = Some(age);
        self
    }
    pub fn window(mut self, segments: usize) -> Self {
        self.window = segments;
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
            Mode::Unordered => PARTIALS * whole,
            Mode::Latest => whole,
            Mode::Reliable => self.window * MAX_FRAGMENT + whole,
        }
    }
}

struct Queued {
    seq: u32,
    next: u16,
    count: u16,
    expires: Option<Instant>,
    data: Vec<u8>,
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
    data: Vec<u8>,
}

#[derive(Default)]
struct Partial {
    /// Zero while the slot is unused.
    count: u16,
    got: u16,
    seq: u64,
    len: usize,
    have: Vec<u64>,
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

pub(crate) struct Channel {
    pub cfg: ChannelConfig,
    spare: Vec<Vec<u8>>,
    /// Messages dropped locally before being sent completely.
    pub dropped: u64,

    // Unreliable, sending.
    next_seq: u32,
    queue: VecDeque<Queued>,
    queued: usize,

    // Reliable, sending. `out[0]` is segment `base`.
    base: u64,
    out: VecDeque<Outgoing>,
    /// Index into `out` of the first segment never sent.
    fresh: usize,
    lost: usize,

    // Unreliable, receiving.
    partials: Vec<Partial>,
    newest: u64,
    delivered: Option<u64>,

    // Reliable, receiving.
    expected: u64,
    held: Vec<Incoming>,
    waiting: usize,
    whole: Vec<u8>,
}

impl Channel {
    pub fn new(cfg: ChannelConfig) -> Self {
        let slots = match cfg.mode {
            Mode::Unordered => PARTIALS,
            Mode::Latest => 1,
            Mode::Reliable => 0,
        };
        Self {
            spare: Vec::new(),
            dropped: 0,
            next_seq: 0,
            queue: VecDeque::new(),
            queued: 0,
            base: 0,
            out: VecDeque::new(),
            fresh: 0,
            lost: 0,
            partials: std::iter::repeat_with(Partial::default)
                .take(slots)
                .collect(),
            newest: 0,
            delivered: None,
            expected: 0,
            held: Vec::new(),
            waiting: 0,
            whole: Vec::new(),
            cfg,
        }
    }

    fn store(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut v = self.spare.pop().unwrap_or_default();
        v.clear();
        v.extend_from_slice(bytes);
        v
    }
    fn recycle(&mut self, v: Vec<u8>) {
        if self.spare.len() < SPARE_BUFFERS && v.capacity() <= 2 * MAX_FRAGMENT {
            self.spare.push(v);
        }
    }

    // ---- sending ----

    /// Nothing is waiting, so a new message may go straight into a packet.
    pub fn idle(&self) -> bool {
        self.queue.is_empty()
            && self.lost == 0
            && self.fresh == self.out.len()
            && self.out.len() < self.cfg.window
    }

    pub fn waiting_to_send(&self) -> bool {
        !self.queue.is_empty() || self.lost > 0 || self.fresh < self.out.len().min(self.cfg.window)
    }

    /// Sequence number for a message sent without queueing.
    pub fn direct(&mut self) -> u32 {
        let seq = self.next_seq;
        self.next_seq = seq.wrapping_add(1);
        seq
    }
    /// Record a single-segment reliable message that is being sent right now.
    /// `None` means the byte limit is reached.
    pub fn direct_reliable(&mut self, payload: &[u8]) -> Option<u32> {
        if self.queued + payload.len() > self.cfg.queue_bytes {
            return None;
        }
        let data = self.store(payload);
        self.queued += payload.len();
        self.out.push_back(Outgoing {
            state: State::Sent,
            more: false,
            data,
        });
        self.fresh = self.out.len();
        Some((self.base + self.out.len() as u64 - 1) as u32)
    }

    /// Returns false if a reliable queue has no room.
    pub fn enqueue(&mut self, now: Instant, payload: &[u8]) -> bool {
        let count = payload.len().div_ceil(MAX_FRAGMENT).max(1);
        if self.cfg.mode == Mode::Reliable {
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
                    data,
                });
            }
            return true;
        }
        // A message already partly on the wire is finished; anything else can go.
        let keep = usize::from(self.queue.front().is_some_and(|q| q.next > 0));
        let latest = self.cfg.mode == Mode::Latest;
        while self.queue.len() > keep
            && (latest
                || self.queue.len() >= 4096
                || self.queued + payload.len() > self.cfg.queue_bytes)
        {
            if let Some(old) = self.queue.remove(keep) {
                self.discard(old);
            }
        }
        let data = self.store(payload);
        self.queued += data.len();
        let seq = self.direct();
        self.queue.push_back(Queued {
            seq,
            next: 0,
            count: count as u16,
            expires: self.cfg.max_age.and_then(|age| now.checked_add(age)),
            data,
        });
        true
    }
    fn discard(&mut self, old: Queued) {
        self.dropped += 1;
        self.queued -= old.data.len();
        self.recycle(old.data);
    }

    /// Offer the next frame to `write`, which returns false if it does not fit.
    /// The result is `None` when nothing can be sent, else whether it was written
    /// and the reliable segment number involved.
    pub fn next_frame(
        &mut self,
        now: Instant,
        write: impl FnOnce(&Data<'_>) -> bool,
    ) -> Option<(bool, Option<u32>)> {
        let (mode, channel) = (self.cfg.mode as u8, self.cfg.id);
        if self.cfg.mode == Mode::Reliable {
            let i = if self.lost > 0 {
                self.out.iter().position(|s| s.state == State::Lost)?
            } else if self.fresh < self.out.len().min(self.cfg.window) {
                self.fresh
            } else {
                return None;
            };
            let seg = &mut self.out[i];
            let number = (self.base + i as u64) as u32;
            let wrote = write(&Data {
                mode,
                channel,
                seq: number,
                fragment: None,
                more: seg.more,
                payload: &seg.data,
            });
            if wrote {
                match seg.state {
                    State::Lost => self.lost -= 1,
                    _ => self.fresh += 1,
                }
                seg.state = State::Sent;
            }
            return Some((wrote, Some(number)));
        }
        while self
            .queue
            .front()
            .is_some_and(|q| q.expires.is_some_and(|t| t <= now))
        {
            let old = self.queue.pop_front()?;
            self.discard(old);
        }
        let q = self.queue.front_mut()?;
        let start = q.next as usize * MAX_FRAGMENT;
        let end = q.data.len().min(start + MAX_FRAGMENT);
        let wrote = write(&Data {
            mode,
            channel,
            seq: q.seq,
            fragment: (q.count > 1).then_some((q.next, q.count)),
            more: false,
            payload: &q.data[start..end],
        });
        if wrote {
            q.next += 1;
            if q.next == q.count
                && let Some(done) = self.queue.pop_front()
            {
                self.queued -= done.data.len();
                self.recycle(done.data);
            }
        }
        Some((wrote, None))
    }

    /// Where a segment sits in `out`, unless it was acknowledged already.
    fn position(&self, number: u32) -> Option<usize> {
        let i = number.wrapping_sub(self.base as u32) as usize;
        (i < self.out.len()).then_some(i)
    }
    pub fn acked(&mut self, number: u32) {
        let Some(i) = self.position(number) else {
            return;
        };
        let Some(seg) = self.out.get_mut(i) else {
            return;
        };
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
    }
    pub fn mark_lost(&mut self, number: u32) {
        if let Some(i) = self.position(number)
            && let Some(seg) = self.out.get_mut(i)
            && seg.state == State::Sent
        {
            seg.state = State::Lost;
            self.lost += 1;
        }
    }

    // ---- receiving ----

    /// Accept an authenticated frame and hand complete messages to `deliver`.
    pub fn receive(
        &mut self,
        d: &Data<'_>,
        mut deliver: impl FnMut(&[u8]),
    ) -> Result<(), Violation> {
        if d.mode != self.cfg.mode as u8 {
            return Err(Violation);
        }
        if self.cfg.mode == Mode::Reliable {
            return self.receive_reliable(d, deliver);
        }
        let Some(seq) = expand(d.seq, self.newest) else {
            return Ok(());
        };
        let latest = self.cfg.mode == Mode::Latest;
        if latest && self.delivered.is_some_and(|last| seq <= last) {
            return Ok(());
        }
        let Some((index, count)) = d.fragment else {
            if d.payload.len() > self.cfg.max_message {
                return Err(Violation);
            }
            self.newest = self.newest.max(seq);
            self.delivered = Some(seq);
            deliver(d.payload);
            return Ok(());
        };
        let last = index.checked_add(1) == Some(count);
        if count < 2
            || index >= count
            || count as usize > self.cfg.max_message.div_ceil(MAX_FRAGMENT)
            || if last {
                d.payload.is_empty()
            } else {
                d.payload.len() != MAX_FRAGMENT
            }
        {
            return Err(Violation);
        }
        // Continue this message, else take a free slot, else evict an older message.
        let slot = match self
            .partials
            .iter()
            .position(|p| p.count > 0 && p.seq == seq)
        {
            Some(i) => i,
            None => {
                let i = (0..self.partials.len())
                    .min_by_key(|&i| {
                        let p = &self.partials[i];
                        (p.count > 0, p.seq)
                    })
                    .ok_or(Violation)?;
                let p = &mut self.partials[i];
                if p.count > 0 && p.seq > seq {
                    return Ok(());
                }
                p.count = count;
                p.got = 0;
                p.seq = seq;
                p.len = 0;
                p.have.clear();
                p.have.resize((count as usize).div_ceil(64), 0);
                p.data.resize(count as usize * MAX_FRAGMENT, 0);
                i
            }
        };
        self.newest = self.newest.max(seq);
        let p = &mut self.partials[slot];
        if p.count != count {
            return Err(Violation);
        }
        let (word, bit) = (index as usize / 64, 1u64 << (index % 64));
        if p.have[word] & bit != 0 {
            return Ok(());
        }
        p.have[word] |= bit;
        p.got += 1;
        let start = index as usize * MAX_FRAGMENT;
        p.data[start..start + d.payload.len()].copy_from_slice(d.payload);
        if last {
            p.len = start + d.payload.len();
        }
        if p.got == count {
            p.count = 0;
            if p.len > self.cfg.max_message {
                return Err(Violation);
            }
            self.delivered = Some(seq);
            deliver(&p.data[..p.len]);
        }
        Ok(())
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
