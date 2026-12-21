use crate::wire::{MAX_PAYLOAD, Mode};
use std::time::Instant;
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub enum Priority {
    Interactive,
    Audio,
    Video,
    Background,
}
#[derive(Clone)]
pub struct Pending {
    pub channel: u8,
    pub mode: Mode,
    pub priority: Priority,
    pub deadline: Instant,
    data: bytes::Bytes,
}
impl Pending {
    pub fn new(
        channel: u8,
        mode: Mode,
        priority: Priority,
        deadline: Instant,
        data: &[u8],
    ) -> Option<Self> {
        (data.len() <= MAX_PAYLOAD).then(|| Self {
            channel,
            mode,
            priority,
            deadline,
            data: bytes::Bytes::copy_from_slice(data),
        })
    }
    pub fn payload(&self) -> &[u8] {
        &self.data
    }
}
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Admission {
    Queued,
    Full,
    Expired,
    Replaced,
}
pub struct Queue {
    slots: usize,
    budget: usize,
    bytes: usize,
    items: std::collections::VecDeque<Pending>,
}
impl Queue {
    pub fn new(slots: usize, budget: usize) -> Self {
        Self {
            slots,
            budget,
            bytes: 0,
            items: Default::default(),
        }
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn depth(&self) -> usize {
        self.items.len()
    }
    pub fn push(&mut self, item: Pending, now: Instant) -> Admission {
        self.expire(now);
        if item.deadline <= now {
            return Admission::Expired;
        }
        if item.mode == Mode::Latest
            && let Some(old) = self
                .items
                .iter_mut()
                .find(|p| p.mode == Mode::Latest && p.channel == item.channel)
        {
            let rest = self.bytes - old.data.len();
            if item.data.len() > self.budget - rest {
                return Admission::Full;
            }
            self.bytes = rest + item.data.len();
            *old = item;
            return Admission::Replaced;
        }
        if self.depth() >= self.slots || item.data.len() > self.budget - self.bytes {
            return Admission::Full;
        }
        self.bytes += item.data.len();
        self.items.push_back(item);
        Admission::Queued
    }
}
impl Queue {
    pub fn expire(&mut self, now: Instant) -> usize {
        let before = self.depth();
        self.items.retain(|p| {
            if p.deadline <= now {
                self.bytes -= p.data.len();
                false
            } else {
                true
            }
        });
        before - self.depth()
    }
}
impl Queue {
    pub fn pop(&mut self, now: Instant) -> Option<Pending> {
        self.select(now, Policy::Priority)
    }
}
impl Queue {
    pub fn cancel(&mut self, channel: u8) -> usize {
        let before = self.depth();
        self.items.retain(|p| {
            if p.channel == channel {
                self.bytes -= p.data.len();
                false
            } else {
                true
            }
        });
        before - self.depth()
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Policy {
    Priority,
    Deadline,
}
impl Queue {
    pub fn select(&mut self, now: Instant, policy: Policy) -> Option<Pending> {
        self.take(now, policy, None).ok().flatten()
    }
}
pub struct Pacer {
    rate: u64,
    capacity: u128,
    credit: u128,
    last: Instant,
}
const UNIT: u128 = 1_000_000_000;
impl Pacer {
    pub fn new(bytes_per_second: u64, burst: u32, now: Instant) -> Option<Self> {
        let capacity = u128::from(burst) * UNIT;
        (bytes_per_second > 0 && burst > 0).then_some(Self {
            rate: bytes_per_second,
            capacity,
            credit: capacity,
            last: now,
        })
    }
    pub fn allow(&mut self, bytes: u32, now: Instant) -> bool {
        let refill = now
            .saturating_duration_since(self.last)
            .as_nanos()
            .saturating_mul(self.rate as u128);
        self.last = self.last.max(now);
        self.credit = self.credit.saturating_add(refill).min(self.capacity);
        let cost = u128::from(bytes) * UNIT;
        if cost > self.credit {
            return false;
        }
        self.credit -= cost;
        true
    }
}
#[derive(Debug)]
pub struct Paced;
impl Queue {
    pub fn take(
        &mut self,
        now: Instant,
        policy: Policy,
        pacer: Option<&mut Pacer>,
    ) -> Result<Option<Pending>, Paced> {
        self.expire(now);
        let Some((index, item)) = self.candidate(policy) else {
            return Ok(None);
        };
        if let Some(p) = pacer
            && !p.allow((item.data.len() + crate::wire::HEADER) as u32, now)
        {
            return Err(Paced);
        }
        let item = self.items.remove(index);
        if let Some(p) = &item {
            self.bytes -= p.data.len()
        }
        Ok(item)
    }
}
impl Pacer {
    pub fn for_datagrams(rate: u64, burst: u32, now: Instant) -> Option<Self> {
        if (burst as usize) < MAX_PAYLOAD + crate::wire::HEADER {
            return None;
        }
        Self::new(rate, burst, now)
    }
    /// None means the requested size can never fit.
    pub fn wait_for(&mut self, bytes: u32, now: Instant) -> Option<std::time::Duration> {
        self.allow(0, now);
        let cost = u128::from(bytes) * UNIT;
        if cost > self.capacity {
            return None;
        }
        let ns = cost.saturating_sub(self.credit).div_ceil(self.rate as u128);
        Some(std::time::Duration::from_nanos(ns as u64))
    }
}
impl Queue {
    fn candidate(&self, policy: Policy) -> Option<(usize, &Pending)> {
        let it = self.items.iter().enumerate();
        match policy {
            Policy::Priority => it.min_by_key(|(_, p)| (p.priority, p.deadline)),
            Policy::Deadline => it.min_by_key(|(_, p)| (p.deadline, p.priority)),
        }
    }
    pub fn wake_after(
        &mut self,
        now: Instant,
        policy: Policy,
        pacer: &mut Pacer,
    ) -> Option<std::time::Duration> {
        self.expire(now);
        let (_, p) = self.candidate(policy)?;
        let expiry = self
            .items
            .iter()
            .map(|p| p.deadline)
            .min()?
            .saturating_duration_since(now);
        let wait = pacer
            .wait_for((p.data.len() + crate::wire::HEADER) as u32, now)
            .unwrap_or(expiry);
        Some(wait.min(expiry))
    }
}
impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("channel", &self.channel)
            .field("bytes", &self.data.len())
            .finish_non_exhaustive()
    }
}
