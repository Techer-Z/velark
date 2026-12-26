//! Statistics. Each needs one clock only: nothing here subtracts a time read on one
//! device from a time read on another and calls it a delay.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// A voice frame that took this much longer than the quickest recent one would have
/// missed its turn in an ordinary jitter buffer.
pub const LATE: Duration = Duration::from_millis(100);
/// Seconds over which "the quickest" is taken, so that drift between two clocks and
/// a change of path do not count as lateness for ever.
const BASE_SECONDS: u64 = 10;
/// Silence this long is worth reporting.
pub const STALL: Duration = Duration::from_millis(500);
const MOST_STALLS: usize = 100;

/// Arrivals of one voice stream.
#[derive(Default)]
pub struct Voice {
    pub received: u32,
    pub late: u32,
    jitter: f64,
    start: Option<Instant>,
    /// Arrival minus capture time of the previous frame, in microseconds.
    previous: Option<i64>,
    /// The smallest such difference in each recent second.
    quickest: VecDeque<(u64, i64)>,
}
impl Voice {
    /// `captured` is on the sender's clock. Its difference to ours is unknown but
    /// steady, so only changes of it mean anything.
    pub fn arrived(&mut self, now: Instant, captured: u64) {
        let since = now.saturating_duration_since(*self.start.get_or_insert(now));
        let transit = (since.as_micros() as i64).saturating_sub(captured.min(1 << 62) as i64);
        let second = since.as_secs();
        self.received = self.received.saturating_add(1);
        // Interarrival jitter as in RFC 3550.
        if let Some(previous) = self.previous.replace(transit) {
            let change = transit.saturating_sub(previous).unsigned_abs() as f64;
            self.jitter += (change - self.jitter) / 16.0;
        }
        while self
            .quickest
            .front()
            .is_some_and(|q| q.0 + BASE_SECONDS <= second)
        {
            self.quickest.pop_front();
        }
        match self.quickest.back_mut() {
            Some(q) if q.0 == second => q.1 = q.1.min(transit),
            _ => self.quickest.push_back((second, transit)),
        }
        let base = self.quickest.iter().map(|q| q.1).min().unwrap_or(transit);
        if transit.saturating_sub(base) > LATE.as_micros() as i64 {
            self.late = self.late.saturating_add(1);
        }
    }
    pub fn jitter(&self) -> Duration {
        Duration::from_micros(self.jitter as u64)
    }
}

/// Watches for times when nothing arrived.
#[derive(Default)]
pub struct Gaps {
    last: Option<Instant>,
    pub longest: Duration,
    pub stalls: u32,
    /// Length of the first stalls, and when each ended.
    pub list: Vec<(Instant, Duration)>,
}
impl Gaps {
    /// Returns the length of a stall that this arrival ended.
    pub fn arrived(&mut self, now: Instant) -> Option<Duration> {
        let gap = now.saturating_duration_since(self.last.replace(now)?);
        self.longest = self.longest.max(gap);
        if gap < STALL {
            return None;
        }
        self.stalls = self.stalls.saturating_add(1);
        if self.list.len() < MOST_STALLS {
            self.list.push((now, gap));
        }
        Some(gap)
    }
}

/// Percentiles of round trips.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub median: f64,
    pub p95: f64,
    pub p99: f64,
    pub worst: f64,
}
impl Summary {
    /// Of times in milliseconds, by nearest rank.
    pub fn of(samples: &[f64]) -> Self {
        let mut sorted = samples.to_vec();
        sorted.sort_by(f64::total_cmp);
        let rank = |percent: usize| {
            let at = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
            sorted.get(at).copied().unwrap_or(0.0)
        };
        Self {
            count: sorted.len(),
            median: rank(50),
            p95: rank(95),
            p99: rank(99),
            worst: rank(100),
        }
    }
}

/// Bytes that arrived, timed by the receiver.
#[derive(Default)]
pub struct Transfer {
    bytes: u64,
    first: Option<Instant>,
    last: Option<Instant>,
}
impl Transfer {
    pub fn arrived(&mut self, now: Instant, bytes: usize) {
        // The first one only starts the clock.
        if self.first.is_some() {
            self.bytes = self.bytes.saturating_add(bytes as u64);
            self.last = Some(now);
        } else {
            self.first = Some(now);
        }
    }
    /// Bytes and the microseconds they took.
    pub fn result(&self) -> (u64, u64) {
        let time = self
            .first
            .zip(self.last)
            .map(|(a, b)| b.saturating_duration_since(a).as_micros() as u64);
        (self.bytes, time.unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn late_frames_are_judged_against_the_quickest() {
        let start = Instant::now();
        let mut v = Voice::default();
        // The sender's clock is far from ours, which must not matter.
        let offset = 1_000_000_000;
        for i in 0..100u32 {
            let delay = if i == 50 { 150 * MS } else { Duration::ZERO };
            v.arrived(start + i * 20 * MS + delay, offset + u64::from(i) * 20_000);
        }
        assert_eq!((v.received, v.late), (100, 1));
        assert!(v.jitter() > Duration::ZERO && v.jitter() < 20 * MS);
    }

    #[test]
    fn a_slower_path_is_late_only_until_it_is_the_usual_one() {
        let start = Instant::now();
        let mut v = Voice::default();
        for i in 0..1500u32 {
            let delay = if i >= 250 { 200 * MS } else { Duration::ZERO };
            v.arrived(start + i * 20 * MS + delay, u64::from(i) * 20_000);
        }
        // Ten seconds hold 500 frames. After them the old path is forgotten.
        assert!((400..=500).contains(&v.late), "{}", v.late);
    }

    #[test]
    fn stalls_and_the_longest_gap() {
        let start = Instant::now();
        let mut g = Gaps::default();
        assert_eq!(g.arrived(start), None);
        assert_eq!(g.arrived(start + 100 * MS), None);
        assert_eq!(g.arrived(start + 900 * MS), Some(800 * MS));
        assert_eq!((g.stalls, g.longest), (1, 800 * MS));
    }

    #[test]
    fn percentiles_and_rates() {
        let samples: Vec<f64> = (1..=100).rev().map(f64::from).collect();
        let s = Summary::of(&samples);
        assert_eq!((s.median, s.p95, s.p99, s.worst), (50.0, 95.0, 99.0, 100.0));
        assert_eq!(Summary::of(&[]).p99, 0.0);
        let start = Instant::now();
        let mut t = Transfer::default();
        for i in 0..=10u32 {
            t.arrived(start + i * 100 * MS, 1000);
        }
        assert_eq!(t.result(), (10_000, 1_000_000));
    }
}
