//! Interpolation for a stream of positions, pointer movements or other samples.
use crate::jitter::newer;
use std::{collections::VecDeque, time::Duration};

const MOST: usize = 32;
const WINDOW: i128 = 2_000_000;

/// Up to 32 recent values from one data stream. Use one monotonic local clock
/// for arrival and display, and a fresh timeline for each new stream.
/// Capture times may have a different origin. They are supplied by the sender,
/// so use your own clock for enforcing limits such as movement speed.
#[derive(Clone, Debug)]
pub struct Timeline<T> {
    samples: VecDeque<(i128, T)>,
    newest: Option<u32>,
    // Local minus remote time, including the fastest transit in two recent windows.
    offset: Option<(i128, i128, i128)>,
}

impl<T> Default for Timeline<T> {
    fn default() -> Self {
        Self {
            samples: VecDeque::new(),
            newest: None,
            offset: None,
        }
    }
}

impl<T> Timeline<T> {
    /// Add a decoded frame. Returns the extra delay over the fastest recent frame.
    /// An out-of-order frame does not change the timeline.
    pub fn add(&mut self, now: Duration, number: u32, captured_at: Duration, value: T) -> Duration {
        // Even the difference of two arbitrary Durations fits in signed microseconds.
        let (now, sent) = (now.as_micros() as i128, captured_at.as_micros() as i128);
        let took = now - sent;
        let delay =
            |offset: i128| Duration::from_micros((took - offset).clamp(0, u64::MAX.into()) as u64);
        if self.newest.is_some_and(|n| !newer(number, n)) {
            return self
                .offset
                .map_or(Duration::ZERO, |(a, _, b)| delay(a.min(b)));
        }
        self.newest = Some(number);
        // A clock that went backwards starts a new run.
        if self.samples.back().is_some_and(|s| sent < s.0) {
            self.samples.clear();
            self.offset = None;
        }
        let (recent, since, before) = match self.offset {
            Some((_, since, _)) if now - since >= 2 * WINDOW => (took, now, took),
            Some((recent, since, _)) if now - since >= WINDOW => (took, now, recent),
            Some((recent, since, before)) => (recent.min(took), since, before),
            None => (took, now, took),
        };
        self.offset = Some((recent, since, before));
        if self.samples.back().is_some_and(|s| sent == s.0) {
            self.samples.pop_back();
        }
        if self.samples.len() == MOST {
            self.samples.pop_front();
        }
        self.samples.push_back((sent, value));
        delay(recent.min(before))
    }

    /// Latest accepted sample, without the display delay.
    pub fn last(&self) -> Option<&T> {
        self.samples.back().map(|s| &s.1)
    }

    /// Show the value `behind` the fastest arrivals, interpolating with a fraction
    /// from 0 to 1. Hold the nearest value outside the buffered interval.
    pub fn at(
        &self,
        now: Duration,
        behind: Duration,
        mix: impl FnOnce(&T, &T, f32) -> T,
    ) -> Option<T>
    where
        T: Clone,
    {
        let (recent, _, before) = self.offset?;
        let then = now.as_micros() as i128 - recent.min(before) - behind.as_micros() as i128;
        let mut samples = self.samples.iter();
        let mut a = samples.next()?;
        if then <= a.0 {
            return Some(a.1.clone());
        }
        for b in samples {
            if then < b.0 {
                let part = (then - a.0) as f32 / (b.0 - a.0) as f32;
                return Some(mix(&a.1, &b.1, part));
            }
            a = b;
        }
        Some(a.1.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_wraps_and_ignores_late_frames_on_another_clock() {
        let ms = Duration::from_millis;
        let mut t = Timeline::default();
        t.add(ms(100), u32::MAX, ms(5000), 1.0);
        assert_eq!(t.add(ms(130), 1, ms(5020), 3.0), ms(10));
        t.add(ms(140), 0, Duration::MAX, 0.0);
        let mix = |a: &f32, b: &f32, f: f32| a + (b - a) * f;
        assert_eq!(t.at(ms(140), ms(30), mix), Some(2.0));
        assert_eq!(t.at(ms(140), Duration::MAX, mix), Some(1.0));
        assert_eq!(t.at(Duration::MAX, ms(0), mix), Some(3.0));
    }

    #[test]
    fn timeline_bounds_history_and_starts_over_on_clock_reset() {
        let mut t = Timeline::default();
        for n in 0..100 {
            let time = Duration::from_secs(n.into());
            t.add(time, n, time, n);
        }
        assert_eq!(t.samples.len(), MOST);
        t.add(Duration::MAX, 100, Duration::MAX, 100);
        t.add(Duration::MAX, 101, Duration::ZERO, 101);
        t.add(Duration::MAX, 102, Duration::ZERO, 102);
        assert_eq!(t.samples.len(), 1);
        assert_eq!(t.last(), Some(&102));
    }
}
