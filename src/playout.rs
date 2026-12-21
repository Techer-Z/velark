use crate::media::{Chunk, Sample};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Hard limit on stored single-chunk samples per stream.
pub const MAX_SLOTS: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    Buffered,
    Invalid,
    Duplicate,
    OutsideWindow,
    Late,
}

#[derive(Debug)]
pub struct Tick {
    pub frame: u32,
    /// Number of earlier ticks discarded because the local consumer stalled.
    pub skipped: u64,
    /// Missing at playout time. The caller chooses a concealment strategy.
    pub sample: Option<Sample>,
}

/// One equal-duration block per consecutive frame ID. Arrival timestamps are local.
pub struct Playout {
    next: u32,
    deadline: Option<Instant>,
    period: Duration,
    slots: VecDeque<Option<Sample>>,
}
impl Playout {
    /// Set the initial frame and its local deadline from trusted application state.
    /// Intervals must be between one millisecond and one second inclusive.
    pub fn new(first: u32, deadline: Instant, period: Duration, slots: usize) -> Option<Self> {
        if !(1..=MAX_SLOTS).contains(&slots)
            || !(Duration::from_millis(1)..=Duration::from_secs(1)).contains(&period)
        {
            return None;
        }
        let mut buffer = VecDeque::with_capacity(slots);
        buffer.resize_with(slots, || None);
        Some(Self {
            next: first,
            deadline: Some(deadline),
            period,
            slots: buffer,
        })
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Validate the entire block and its time slot before copying payload bytes.
    pub fn insert(&mut self, chunk: Chunk<'_>, arrival: Instant) -> Admission {
        if !chunk.valid() || chunk.count != 1 {
            return Admission::Invalid;
        }
        let index = chunk.frame.wrapping_sub(self.next) as usize;
        if index >= self.slots.len() {
            return Admission::OutsideWindow;
        }
        let Some(due) = self
            .deadline
            .and_then(|d| d.checked_add(self.period * index as u32))
        else {
            return Admission::Late;
        };
        if arrival >= due {
            return Admission::Late;
        }
        if self.slots[index].is_some() {
            return Admission::Duplicate;
        }
        self.slots[index] = Some(Sample {
            frame: chunk.frame,
            timestamp: chunk.timestamp,
            data: chunk.data.to_vec(),
        });
        Admission::Buffered
    }

    /// Return the most recent due tick, skipping any older ones in bounded work.
    /// If the platform cannot represent the next deadline the buffer becomes inert.
    pub fn poll(&mut self, now: Instant) -> Option<Tick> {
        let elapsed = now.checked_duration_since(self.deadline?)?.as_nanos();
        let interval = self.period.as_nanos();
        let skipped = elapsed / interval;
        let frame = self.next.wrapping_add(skipped as u32);
        let sample = if skipped < self.slots.len() as u128 {
            self.slots[skipped as usize].take()
        } else {
            None
        };
        let discard = (skipped + 1).min(self.slots.len() as u128) as usize;
        for _ in 0..discard {
            self.slots.pop_front();
            self.slots.push_back(None);
        }
        self.next = frame.wrapping_add(1);
        let until_next = Duration::from_nanos((interval - elapsed % interval) as u64);
        self.deadline = now.checked_add(until_next);
        Some(Tick {
            frame,
            skipped: u64::try_from(skipped).unwrap_or(u64::MAX),
            sample,
        })
    }
}
