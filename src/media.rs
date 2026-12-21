pub const PREFIX: usize = 12;
pub const BODY: usize = crate::wire::MAX_PAYLOAD - PREFIX;
pub const MAX_PARTS: u16 = 256;
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Chunk<'a> {
    pub frame: u32,
    pub timestamp: u32,
    pub index: u16,
    pub count: u16,
    pub data: &'a [u8],
}
impl Chunk<'_> {
    pub fn valid(&self) -> bool {
        self.index < self.count && self.count <= MAX_PARTS && (1..=BODY).contains(&self.data.len())
    }
    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.valid() {
            return None;
        }
        let mut out = Vec::with_capacity(PREFIX + self.data.len());
        self.append_to(&mut out);
        Some(out)
    }
    pub(crate) fn append_to(&self, out: &mut Vec<u8>) {
        out.extend(self.frame.to_be_bytes());
        out.extend(self.timestamp.to_be_bytes());
        out.extend(self.index.to_be_bytes());
        out.extend(self.count.to_be_bytes());
        out.extend_from_slice(self.data);
    }
}
impl<'a> Chunk<'a> {
    pub fn parse(input: &'a [u8]) -> Option<Self> {
        let (head, data) = input.split_at_checked(PREFIX)?;
        let mut b = head;
        use bytes::Buf;
        let part = Self {
            frame: b.get_u32(),
            timestamp: b.get_u32(),
            index: b.get_u16(),
            count: b.get_u16(),
            data,
        };
        part.valid().then_some(part)
    }
}
pub fn chunks(
    frame: u32,
    timestamp: u32,
    data: &[u8],
    payload_limit: usize,
) -> Option<impl ExactSizeIterator<Item = Chunk<'_>>> {
    let size = payload_limit
        .min(crate::wire::MAX_PAYLOAD)
        .checked_sub(PREFIX + 1)?
        + 1;
    let count = data.len().div_ceil(size);
    if !(1..=usize::from(MAX_PARTS)).contains(&count) {
        return None;
    }
    Some(data.chunks(size).enumerate().map(move |(i, data)| Chunk {
        frame,
        timestamp,
        index: i as u16,
        count: count as u16,
        data,
    }))
}
pub struct Assembly {
    bytes: usize,
    frame: u32,
    timestamp: u32,
    parts: Vec<Option<Box<[u8]>>>,
    remaining: usize,
}
#[derive(PartialEq, Eq, Debug)]
pub enum Part {
    Invalid,
    Duplicate,
    Added,
    Complete,
}
impl Assembly {
    pub fn start(p: Chunk<'_>) -> Option<Self> {
        if !p.valid() {
            return None;
        }
        let mut a = Self {
            bytes: 0,
            frame: p.frame,
            timestamp: p.timestamp,
            parts: vec![None; p.count as usize],
            remaining: p.count as usize,
        };
        a.insert(p);
        Some(a)
    }
    pub fn insert(&mut self, p: Chunk<'_>) -> Part {
        if !p.valid()
            || p.frame != self.frame
            || p.timestamp != self.timestamp
            || p.count as usize != self.parts.len()
        {
            return Part::Invalid;
        }
        let slot = &mut self.parts[p.index as usize];
        if slot.is_some() {
            return Part::Duplicate;
        }
        *slot = Some(p.data.into());
        self.remaining -= 1;
        self.bytes += p.data.len();
        if self.remaining == 0 {
            Part::Complete
        } else {
            Part::Added
        }
    }
    pub fn finish(self) -> Option<Vec<u8>> {
        if self.remaining != 0 {
            return None;
        }
        let mut out = Vec::with_capacity(self.bytes);
        for part in self.parts {
            out.extend_from_slice(&part?);
        }
        Some(out)
    }
}
impl Assembly {
    pub fn buffered(&self) -> usize {
        self.bytes
    }
}
use std::time::{Duration, Instant};
pub struct TimedFrame {
    inner: Assembly,
    deadline: Instant,
}
impl TimedFrame {
    pub fn start(p: Chunk<'_>, now: Instant, ttl: Duration) -> Option<Self> {
        if ttl.is_zero() {
            return None;
        }
        Some(Self {
            inner: Assembly::start(p)?,
            deadline: now.checked_add(ttl)?,
        })
    }
    pub fn expired(&self, now: Instant) -> bool {
        now >= self.deadline
    }
    pub fn insert(&mut self, p: Chunk<'_>, now: Instant) -> Option<Part> {
        (!self.expired(now)).then(|| self.inner.insert(p))
    }
    pub fn finish(self, now: Instant) -> Option<Vec<u8>> {
        if self.expired(now) {
            return None;
        }
        self.inner.finish()
    }
}
#[derive(PartialEq, Eq)]
pub struct Sample {
    pub frame: u32,
    pub timestamp: u32,
    pub data: Vec<u8>,
}
pub struct Reassembler {
    latest: crate::LatestSequence,
    current: Option<TimedFrame>,
    ttl: Duration,
}
impl Reassembler {
    pub fn new(ttl: Duration) -> Self {
        Self {
            latest: Default::default(),
            current: None,
            ttl,
        }
    }
    pub fn expire(&mut self, now: Instant) {
        if self.current.as_ref().is_some_and(|x| x.expired(now)) {
            self.current = None
        }
    }
    pub fn push(&mut self, p: Chunk<'_>, now: Instant) -> Option<Sample> {
        self.expire(now);
        if !p.valid() {
            return None;
        }
        if self.latest.accept(p.frame) {
            self.current = TimedFrame::start(p, now, self.ttl)
        } else if self.current.as_mut()?.insert(p, now)? != Part::Complete {
            return None;
        }
        if self.current.as_ref()?.inner.remaining != 0 {
            return None;
        }
        let data = self.current.take()?.finish(now)?;
        Some(Sample {
            frame: p.frame,
            timestamp: p.timestamp,
            data,
        })
    }
}
pub struct SampleClock {
    rate: std::num::NonZeroU32,
    ticks: u32,
}
impl SampleClock {
    pub fn new(rate: u32, initial: u32) -> Option<Self> {
        Some(Self {
            rate: rate.try_into().ok()?,
            ticks: initial,
        })
    }
    pub fn advance(&mut self, frames: u32) -> u32 {
        let start = self.ticks;
        self.ticks = self.ticks.wrapping_add(frames);
        start
    }
    pub fn duration(&self, frames: u32) -> Duration {
        Duration::from_nanos(u64::from(frames) * 1_000_000_000 / u64::from(self.rate.get()))
    }
}
impl std::fmt::Debug for Sample {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sample")
            .field("frame", &self.frame)
            .field("bytes", &self.data.len())
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for Chunk<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chunk")
            .field("frame", &self.frame)
            .field("bytes", &self.data.len())
            .finish_non_exhaustive()
    }
}
