//! Holds voice frames until their time has come. No network, no clock of its own.
//!
//! The sender stamps each frame with its own clock, so only differences of capture times
//! mean anything. `arrival - capture` is the transit time plus an unknown constant. Its
//! smallest recent value stands for the fastest path, and everything above it is jitter.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// One encoded unit of a stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Counts up with every push of the sender, and wraps around.
    pub number: u32,
    /// The clock of the sender, from an arbitrary start. Only differences mean anything.
    pub captured_at: Duration,
    pub data: Vec<u8>,
}

/// No frame plays later than this after the fastest path would have delivered it.
pub(crate) const MAX_DELAY: Duration = Duration::from_millis(150);
/// The least that is added on a clean link, to absorb the timer and small ripples.
pub(crate) const MIN_DELAY: Duration = Duration::from_millis(10);
/// Before anything is known about the link.
const START_DELAY: i64 = 20_000;
/// Room above the worst jitter seen.
const MARGIN: i64 = 5_000;
/// The delay falls by one part in this of the time that passed: 10 ms each second.
const SHRINK: i64 = 100;
/// Transit times are remembered in slots of a second, this many. Short enough that clock
/// drift moves little within it, long enough that the delay does not sag between spikes.
const SLOTS: i64 = 6;
const SLOT: i64 = 1_000_000;
/// More than this above the fastest path means the clock of the sender jumped.
const JUMP: i64 = 10_000_000;
/// Bounds of what waits, so that a flood cannot fill the memory.
pub(crate) const MAX_FRAMES: usize = 64;
pub(crate) const MAX_BYTES: usize = 64 * 1024;

const MAX: i64 = MAX_DELAY.as_micros() as i64;

/// Is `a` later in the sequence than `b`, across the wraparound?
pub(crate) fn newer(a: u32, b: u32) -> bool {
    a.wrapping_sub(b) as i32 > 0
}

struct Held {
    frame: Frame,
    /// Capture time since that of the first frame, and arrival since its arrival.
    captured: i64,
    arrived: i64,
}

struct Slot {
    second: i64,
    least: i64,
    most: i64,
}

#[derive(Default)]
pub(crate) struct Jitter {
    /// Arrival and capture time of the first frame. All microseconds count from these.
    anchor: Option<(Instant, u64)>,
    slots: VecDeque<Slot>,
    delay: i64,
    updated: i64,
    /// In order of their numbers.
    held: VecDeque<Held>,
    bytes: usize,
    /// The number of the frame that played last.
    played: Option<u32>,
}
impl Jitter {
    pub fn push(&mut self, now: Instant, frame: Frame) {
        let micros = u64::try_from(frame.captured_at.as_micros()).unwrap_or(u64::MAX);
        let first = self.anchor.is_none();
        let (start, base) = *self.anchor.get_or_insert((now, micros));
        let arrived = since(start, now);
        let captured = micros.wrapping_sub(base) as i64;
        if first {
            self.delay = START_DELAY;
            self.updated = arrived;
        }
        self.measure(arrived, arrived.saturating_sub(captured));
        if self.played.is_some_and(|p| !newer(frame.number, p)) {
            return;
        }
        let at = self
            .held
            .iter()
            .rposition(|h| !newer(h.frame.number, frame.number));
        if at.is_some_and(|i| self.held[i].frame.number == frame.number) {
            return;
        }
        self.bytes += frame.data.len();
        let held = Held {
            frame,
            captured,
            arrived,
        };
        self.held.insert(at.map_or(0, |i| i + 1), held);
        while self.held.len() > MAX_FRAMES || self.bytes > MAX_BYTES {
            self.take();
        }
    }

    /// Learn from the transit time of one frame.
    fn measure(&mut self, arrived: i64, transit: i64) {
        let second = arrived / SLOT;
        self.slots.retain(|s| s.second > second - SLOTS);
        if self
            .least()
            .is_some_and(|l| transit.saturating_sub(l) > JUMP)
        {
            self.slots.clear();
        }
        let least = self.least().map_or(transit, |l| l.min(transit));
        // A straggler beyond the limit is lost anyway and must not hold back the others.
        let most = if transit.saturating_sub(least) <= MAX {
            transit
        } else {
            least
        };
        match self.slots.back_mut() {
            Some(s) if s.second == second => {
                s.least = s.least.min(transit);
                s.most = s.most.max(most);
            }
            _ => self.slots.push_back(Slot {
                second,
                least: transit,
                most,
            }),
        }
        let worst = self.slots.iter().map(|s| s.most).max().unwrap_or(least);
        let target = (worst.saturating_sub(least).saturating_add(MARGIN))
            .clamp(MIN_DELAY.as_micros() as i64, MAX);
        // Up at once, down slowly.
        let fallen = (arrived - self.updated).clamp(0, SLOT) / SHRINK;
        self.delay = target.max(self.delay - fallen);
        self.updated = arrived;
    }

    fn least(&self) -> Option<i64> {
        self.slots.iter().map(|s| s.least).min()
    }

    /// When the frame should play, in microseconds since the start. Never more than the
    /// limit after it arrived, whatever the capture times claim.
    fn due(&self, h: &Held) -> i64 {
        let planned = self.planned(h, self.delay);
        planned.min(h.arrived.saturating_add(MAX)).max(0)
    }
    fn planned(&self, h: &Held, delay: i64) -> i64 {
        let least = self.least().unwrap_or(0);
        h.captured.saturating_add(least).saturating_add(delay)
    }

    fn take(&mut self) -> Option<Held> {
        let h = self.held.pop_front()?;
        self.bytes -= h.frame.data.len();
        Some(h)
    }

    /// The next frame whose time has come. Call until it returns `None`.
    pub fn pop(&mut self, now: Instant) -> Option<Frame> {
        let (start, _) = self.anchor?;
        let now = since(start, now);
        while self.held.front().is_some_and(|h| self.due(h) <= now) {
            let h = self.take()?;
            // We were called too late for this one.
            if now > self.planned(&h, MAX) {
                continue;
            }
            self.played = Some(h.frame.number);
            return Some(h.frame);
        }
        None
    }

    /// When `pop` has something to do next. `None` if nothing waits.
    pub fn wake(&self) -> Option<Instant> {
        let (start, _) = self.anchor?;
        let due = self.due(self.held.front()?);
        Some(start + Duration::from_micros(due as u64))
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

fn since(start: Instant, now: Instant) -> i64 {
    i64::try_from(now.saturating_duration_since(start).as_micros()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1000;

    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, below: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 8) % below.max(1)
        }
    }

    /// One frame on its way: all times in microseconds of the receiver.
    #[derive(Clone, Copy)]
    struct Trip {
        number: u32,
        sent: u64,
        arrives: u64,
        captured: u64,
    }

    struct Run {
        /// Number, send time and playout time of everything that played.
        played: Vec<(u32, u64, u64)>,
        most_held: usize,
    }

    fn frame(number: u32, captured: u64) -> Frame {
        Frame {
            number,
            captured_at: Duration::from_micros(captured),
            data: number.to_be_bytes().to_vec(),
        }
    }

    /// Feed the trips to a buffer and call it exactly when it asks.
    fn play(mut trips: Vec<Trip>) -> Run {
        trips.sort_by_key(|t| t.arrives);
        let start = Instant::now();
        let at = |us: u64| start + Duration::from_micros(us);
        let mut jitter = Jitter::default();
        let mut run = Run {
            played: vec![],
            most_held: 0,
        };
        let sent: std::collections::HashMap<_, _> =
            trips.iter().map(|t| (t.number, t.sent)).collect();
        let mut next = 0;
        loop {
            let arrival = trips.get(next).map(|t| at(t.arrives));
            let wake = jitter.wake();
            match (arrival, wake) {
                (Some(a), w) if w.is_none_or(|w| a < w) => {
                    let t = trips[next];
                    jitter.push(a, frame(t.number, t.captured));
                    next += 1;
                }
                (_, Some(w)) => {
                    while let Some(f) = jitter.pop(w) {
                        assert_eq!(f.data, f.number.to_be_bytes());
                        let us = w.duration_since(start).as_micros() as u64;
                        run.played.push((f.number, sent[&f.number], us));
                    }
                    assert!(jitter.wake().is_none_or(|next| next > w), "would spin");
                }
                _ => break,
            }
            run.most_held = run.most_held.max(jitter.held.len());
            assert_eq!(jitter.wake().is_some(), !jitter.is_empty());
        }
        run
    }

    struct Path {
        delay: u64,
        jitter: u64,
        loss: u64,
        repeat: u64,
        /// Parts per million that the clock of the sender runs fast.
        drift: i64,
        first: u32,
        /// One frame in this many is followed by a pause.
        pause: u64,
    }
    impl Path {
        fn clean() -> Self {
            Self {
                delay: 40 * MS,
                jitter: 0,
                loss: 0,
                repeat: 0,
                drift: 0,
                first: 0,
                pause: 0,
            }
        }
        fn trips(&self, seed: u64, frames: u32) -> Vec<Trip> {
            let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let (mut now, mut trips) = (0u64, vec![]);
            // The clock of the sender starts anywhere.
            let origin = dice.roll(u64::MAX / 2);
            for i in 0..frames {
                now += 20 * MS;
                if self.pause > 0 && dice.roll(self.pause) == 0 {
                    now += dice.roll(20_000 * MS);
                }
                let drifted = (now as i64 + now as i64 * self.drift / 1_000_000) as u64;
                let mut trip = Trip {
                    number: self.first.wrapping_add(i),
                    sent: now,
                    arrives: 0,
                    captured: origin + drifted,
                };
                if dice.roll(100) < self.loss {
                    continue;
                }
                let copies = 1 + u64::from(dice.roll(100) < self.repeat);
                for _ in 0..copies {
                    trip.arrives = now + self.delay + dice.roll(self.jitter + 1);
                    trips.push(trip);
                }
            }
            trips
        }
    }

    fn latest(run: &Run, after: usize) -> u64 {
        let all = run.played.iter().skip(after);
        all.map(|p| p.2 - p.1).max().unwrap()
    }
    fn in_order(run: &Run) {
        assert!(run.played.windows(2).all(|w| newer(w[1].0, w[0].0)));
    }

    #[test]
    fn a_clean_link_adds_only_the_least_delay() {
        let run = play(Path::clean().trips(1, 1000));
        assert_eq!(run.played.len(), 1000);
        // After the start delay has drained away.
        let added = latest(&run, 100) - 40 * MS;
        assert_eq!(added, MIN_DELAY.as_micros() as u64, "added {added} us");
    }

    #[test]
    fn jitter_and_loss_cost_only_what_was_lost() {
        for seed in 1..30 {
            let path = Path {
                jitter: 40 * MS,
                loss: 10,
                repeat: 5,
                ..Path::clean()
            };
            let trips = path.trips(seed, 2000);
            let mut arrived: Vec<_> = trips.iter().map(|t| t.number).collect();
            arrived.dedup();
            let run = play(trips);
            in_order(&run);
            assert!(run.played.len() * 100 >= arrived.len() * 99, "seed {seed}");
            assert!(latest(&run, 0) <= 40 * MS + MAX_DELAY.as_micros() as u64);
            // Steady: the delay settles a little above the jitter.
            assert!(latest(&run, 200) <= 40 * MS + 47 * MS, "seed {seed}");
        }
    }

    #[test]
    fn the_delay_grows_at_once_and_shrinks_slowly() {
        let start = Instant::now();
        let mut jitter = Jitter::default();
        let mut push = |i: u64, late: u64| {
            let at = start + Duration::from_micros(i * 20 * MS + late);
            jitter.push(at, frame(i as u32, i * 20 * MS));
            while jitter.pop(at).is_some() {}
            jitter.delay
        };
        for i in 0..500 {
            push(i, 0);
        }
        assert_eq!(push(500, 0), 10 * MS as i64);
        assert_eq!(push(501, 60 * MS), 65 * MS as i64);
        // Still held for the whole window, then 10 ms each second.
        assert_eq!(push(750, 0), 65 * MS as i64);
        let mut last = 0;
        for i in 751..1000 {
            last = push(i, 0);
        }
        assert!((20 * MS as i64..30 * MS as i64).contains(&last), "{last}");
    }

    #[test]
    fn a_drifting_clock_neither_piles_up_nor_starves() {
        for drift in [200, -200] {
            let path = Path {
                jitter: 10 * MS,
                drift,
                ..Path::clean()
            };
            // Ten minutes, in which the clocks move 120 ms apart.
            let run = play(path.trips(3, 30_000));
            in_order(&run);
            assert!(run.played.len() >= 29_900, "{drift}: {}", run.played.len());
            assert!(latest(&run, 100) <= 40 * MS + 25 * MS, "{drift}");
            assert!(run.most_held <= 4, "{drift}: {}", run.most_held);
        }
    }

    #[test]
    fn talk_spurts_and_wraparound_lose_nothing() {
        for seed in 1..20 {
            let path = Path {
                jitter: 30 * MS,
                first: u32::MAX - 500,
                pause: 50,
                ..Path::clean()
            };
            let run = play(path.trips(seed, 1000));
            in_order(&run);
            assert!(run.played.len() >= 990, "seed {seed}: {}", run.played.len());
            assert!(latest(&run, 0) <= 40 * MS + MAX_DELAY.as_micros() as u64);
        }
    }

    #[test]
    fn a_gap_does_not_hold_up_what_follows() {
        let mut trips = Path::clean().trips(1, 200);
        trips.retain(|t| !(150..160).contains(&t.number));
        let run = play(trips);
        let after = run.played.iter().find(|p| p.0 == 160).unwrap();
        assert_eq!(after.2 - after.1, 50 * MS);
    }

    #[test]
    fn stragglers_beyond_the_limit_are_dropped_and_do_not_slow_the_rest() {
        let mut trips = Path::clean().trips(1, 500);
        trips[300].arrives += 400 * MS;
        let run = play(trips);
        assert_eq!(run.played.len(), 499);
        assert_eq!(latest(&run, 100), 50 * MS);
    }

    #[test]
    fn a_frame_is_dropped_if_the_caller_comes_too_late() {
        let start = Instant::now();
        let mut jitter = Jitter::default();
        jitter.push(start, frame(1, 0));
        assert_eq!(jitter.pop(start + Duration::from_secs(1)), None);
        assert!(jitter.is_empty());
    }

    /// Anything a hostile sender may claim: no panic, order kept, memory and waiting bounded.
    #[test]
    fn random_input_stays_in_bounds() {
        for seed in 1..300u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let start = Instant::now();
            let mut jitter = Jitter::default();
            let (mut now, mut last) = (start, None);
            let wild = seed % 3 == 0;
            for i in 0..600u32 {
                now += Duration::from_micros(dice.roll(if wild { 3000 * MS } else { 40 * MS }));
                let number = match dice.roll(10) {
                    0 if wild => dice.roll(u64::MAX) as u32,
                    _ => i.wrapping_add(dice.roll(8) as u32),
                };
                let captured = match dice.roll(8) {
                    0 => dice.roll(u64::MAX),
                    1 => u64::MAX - dice.roll(10),
                    _ => u64::from(i) * 20 * MS,
                };
                let size = dice.roll(if wild { 40_000 } else { 100 }) as usize;
                let mut f = frame(number, captured);
                f.data = vec![0; size];
                jitter.push(now, f);
                assert!(jitter.held.len() <= MAX_FRAMES && jitter.bytes <= MAX_BYTES);
                assert_eq!(
                    jitter.bytes,
                    jitter.held.iter().map(|h| h.frame.data.len()).sum()
                );
                assert!(jitter.wake().is_none_or(|w| w <= now + MAX_DELAY));
                while let Some(f) = jitter.pop(now) {
                    assert!(last.is_none_or(|l| newer(f.number, l)), "seed {seed}");
                    last = Some(f.number);
                }
                assert!(jitter.wake().is_none_or(|w| w > now));
            }
        }
    }
}
