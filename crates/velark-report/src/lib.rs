//! Private network diagnostics. A [`Recorder`] watches the counters of one connection, the
//! [`Report`] it makes is plain text with numbers only, [`explain`] says what they mean and
//! [`replay`] runs made-up traffic over a network that behaves the same.
#![forbid(unsafe_code)]

mod explain;
pub mod replay;
mod text;

pub use explain::{Finding, Kind, explain};
pub use text::{MAX_TEXT, ParseError};

use std::{collections::VecDeque, time::Duration};
use velark_native::Stats;

/// Windows of one second that are kept: the last three minutes.
pub const FINE: usize = 180;
/// Older windows. When these are full, neighbours are merged, so a call of any length
/// stays covered in the same memory.
pub const COARSE: usize = 180;
/// The first length of an older window, in seconds.
const SPAN: u32 = 10;
/// Silence from the other side that a person notices.
const STALL_MS: u32 = 500;
/// A longer gap between samples means the computer slept: nothing can be said about it.
const ASLEEP: Duration = Duration::from_secs(5);

/// The way the packets take. It names no address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    SameComputer,
    Lan,
    #[default]
    Direct,
    Relayed,
}

/// A stretch of the call. It holds numbers and a [`Route`] only, so that nothing private
/// can be written into a report: keep it that way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    /// Seconds since the recording began. Never a time of day.
    pub from_s: u32,
    /// Seconds that this window stands for.
    pub secs: u32,
    pub route: Route,
    /// Samples that knew the round trip, which weigh the average.
    pub samples: u32,
    pub rtt_ms: u32,
    pub rtt_max_ms: u32,
    /// The round trip of an empty path, or 0 if unknown.
    pub floor_ms: u32,
    /// The largest variation of the round trip.
    pub jitter_ms: u32,
    /// Packets that we sent, and how many of those were lost.
    pub sent: u32,
    pub lost: u32,
    /// Of the lost ones, those that went many at once, and how often that happened.
    pub burst_lost: u32,
    pub bursts: u32,
    /// The worst share lost in one sample, in a thousand.
    pub worst_loss: u32,
    pub received: u32,
    /// Kilobytes of repair data sent.
    pub repair_kb: u32,
    /// Messages that we gave up.
    pub dropped: u32,
    /// Incoming packets or messages that had to be rebuilt: loss on the way to us.
    pub rebuilt: u32,
    /// The most that waited here to be sent.
    pub queue_kb: u32,
    /// What congestion control let through, in kilobytes a second.
    pub rate_kbs: u32,
    /// Times nothing arrived for half a second or more, all of that time, and the longest.
    pub stalls: u32,
    pub stall_ms: u32,
    pub longest_stall_ms: u32,
    /// Changes of the path.
    pub paths: u32,
}
impl Window {
    /// Both together. `later` follows `self`.
    fn merge(&mut self, later: &Window) {
        let weigh = |a: u32, b: u32| {
            let n = u64::from(self.samples) + u64::from(later.samples);
            let sum =
                u64::from(a) * u64::from(self.samples) + u64::from(b) * u64::from(later.samples);
            (sum.checked_div(n).unwrap_or(0)) as u32
        };
        self.rtt_ms = weigh(self.rtt_ms, later.rtt_ms);
        self.rate_kbs = weigh(self.rate_kbs, later.rate_kbs);
        self.samples = self.samples.saturating_add(later.samples);
        self.secs = (later.from_s + later.secs).saturating_sub(self.from_s);
        self.route = later.route;
        self.floor_ms = match (self.floor_ms, later.floor_ms) {
            (0, x) | (x, 0) => x,
            (a, b) => a.min(b),
        };
        for (mine, theirs) in [
            (&mut self.rtt_max_ms, later.rtt_max_ms),
            (&mut self.jitter_ms, later.jitter_ms),
            (&mut self.worst_loss, later.worst_loss),
            (&mut self.queue_kb, later.queue_kb),
            (&mut self.longest_stall_ms, later.longest_stall_ms),
        ] {
            *mine = (*mine).max(theirs);
        }
        for (mine, theirs) in [
            (&mut self.sent, later.sent),
            (&mut self.lost, later.lost),
            (&mut self.burst_lost, later.burst_lost),
            (&mut self.bursts, later.bursts),
            (&mut self.received, later.received),
            (&mut self.repair_kb, later.repair_kb),
            (&mut self.dropped, later.dropped),
            (&mut self.rebuilt, later.rebuilt),
            (&mut self.stalls, later.stalls),
            (&mut self.stall_ms, later.stall_ms),
            (&mut self.paths, later.paths),
        ] {
            *mine = mine.saturating_add(theirs);
        }
    }
}

/// What was recorded, oldest first. At most [`COARSE`] + [`FINE`] windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub windows: Vec<Window>,
}

fn small(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Watches one connection. Feed it about four times a second.
#[derive(Debug)]
pub struct Recorder {
    old: Vec<Window>,
    /// The length that older windows grow to.
    span: u32,
    fine: VecDeque<Window>,
    /// The second being filled. Its averages are still sums.
    now: Option<(Window, u64, u64)>,
    last: Option<(Duration, Stats)>,
    /// Silence so far, and what we sent into it.
    quiet_ms: u32,
    quiet_sent: u64,
    /// Totals since the start, to know what is unusual.
    sent: u64,
    lost: u64,
    paths: u32,
}
impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}
impl Recorder {
    pub fn new() -> Self {
        Self {
            old: Vec::with_capacity(COARSE),
            span: SPAN,
            fine: VecDeque::with_capacity(FINE),
            now: None,
            last: None,
            quiet_ms: 0,
            quiet_sent: 0,
            sent: 0,
            lost: 0,
            paths: 0,
        }
    }

    /// This computer changed its network, or the connection was made again. The engine
    /// only counts the changes of the other side.
    pub fn path_changed(&mut self) {
        self.paths = self.paths.saturating_add(1);
    }

    /// `at` counts from any fixed start, such as the beginning of the call.
    pub fn sample(&mut self, at: Duration, stats: &Stats, route: Route) {
        let second = small(at.as_secs());
        if self.now.is_some_and(|(w, ..)| w.from_s < second)
            && let Some(done) = self.now.take()
        {
            self.keep(close(done));
        }
        let (mut w, mut rtt, mut rate) = self.now.take().unwrap_or((
            Window {
                from_s: second,
                secs: 1,
                ..Window::default()
            },
            0,
            0,
        ));
        w.route = route;
        if let Some(t) = stats.smoothed_rtt {
            let ms = small(t.as_millis() as u64);
            w.samples += 1;
            rtt += u64::from(ms);
            rate += stats.send_rate / 1000;
            w.rtt_max_ms = w.rtt_max_ms.max(ms);
            w.jitter_ms = w
                .jitter_ms
                .max(small(stats.rtt_variation.as_millis() as u64));
        }
        if let Some(t) = stats.min_rtt {
            let ms = small(t.as_millis() as u64).max(1);
            w.floor_ms = if w.floor_ms == 0 {
                ms
            } else {
                w.floor_ms.min(ms)
            };
        }
        w.queue_kb = w.queue_kb.max(small(stats.queued_bytes as u64 / 1000));
        w.paths = w.paths.saturating_add(std::mem::take(&mut self.paths));
        match self.last {
            // Counters that went back belong to a new session.
            Some((_, then)) if stats.packets_sent < then.packets_sent => {
                w.paths = w.paths.saturating_add(1);
                self.quiet_ms = 0;
                self.quiet_sent = 0;
            }
            Some((before, then)) => {
                let since = |a: u64, b: u64| small(a.saturating_sub(b));
                let sent = since(stats.packets_sent, then.packets_sent);
                let lost = since(stats.packets_lost, then.packets_lost);
                w.sent = w.sent.saturating_add(sent);
                w.lost = w.lost.saturating_add(lost);
                if sent > 0 {
                    let share = small(u64::from(lost) * 1000 / u64::from(sent)).min(1000);
                    w.worst_loss = w.worst_loss.max(share);
                    // Many at once, and far more than is usual for this call.
                    let usual = (self.lost * 1000).checked_div(self.sent).unwrap_or(0);
                    if lost >= 3 && share >= 200 && u64::from(share) >= usual * 3 {
                        w.burst_lost = w.burst_lost.saturating_add(lost);
                        w.bursts += 1;
                    }
                }
                self.sent = self.sent.saturating_add(sent.into());
                self.lost = self.lost.saturating_add(lost.into());
                let came = since(stats.packets_received, then.packets_received);
                w.received = w.received.saturating_add(came);
                let repair = stats.redundant_bytes / 1000;
                w.repair_kb = w
                    .repair_kb
                    .saturating_add(since(repair, then.redundant_bytes / 1000));
                let dropped = since(stats.messages_dropped, then.messages_dropped);
                w.dropped = w.dropped.saturating_add(dropped);
                let rebuilt = |s: &Stats| s.packets_rebuilt.saturating_add(s.messages_rebuilt);
                w.rebuilt = w
                    .rebuilt
                    .saturating_add(since(rebuilt(stats), rebuilt(&then)));
                w.paths = w
                    .paths
                    .saturating_add(since(stats.migrations, then.migrations));
                self.silence(&mut w, at.saturating_sub(before), came, sent);
            }
            None => {}
        }
        self.last = Some((at, *stats));
        self.now = Some((w, rtt, rate));
    }

    fn silence(&mut self, w: &mut Window, gap: Duration, came: u32, sent: u32) {
        if gap > ASLEEP {
            (self.quiet_ms, self.quiet_sent) = (0, 0);
        } else if came == 0 {
            self.quiet_ms = self.quiet_ms.saturating_add(gap.as_millis() as u32);
            self.quiet_sent = self.quiet_sent.saturating_add(sent.into());
        } else {
            // An idle connection is silent too, but nobody is waiting then.
            if self.quiet_ms >= STALL_MS && self.quiet_sent > 0 {
                stall(w, self.quiet_ms);
            }
            (self.quiet_ms, self.quiet_sent) = (0, 0);
        }
    }

    fn keep(&mut self, w: Window) {
        if self.fine.len() == FINE
            && let Some(oldest) = self.fine.pop_front()
        {
            self.age(oldest);
        }
        self.fine.push_back(w);
    }

    fn age(&mut self, w: Window) {
        if let Some(last) = self.old.last_mut()
            && w.from_s < last.from_s.saturating_add(self.span)
        {
            return last.merge(&w);
        }
        if self.old.len() == COARSE {
            for i in 0..COARSE / 2 {
                let mut pair = self.old[2 * i];
                pair.merge(&self.old[2 * i + 1]);
                self.old[i] = pair;
            }
            self.old.truncate(COARSE / 2);
            self.span = self.span.saturating_mul(2);
        }
        self.old.push(w);
    }

    /// Everything so far, the unfinished second and an ongoing silence too.
    pub fn report(&self) -> Report {
        let mut windows = self.old.clone();
        windows.extend(&self.fine);
        if let Some(now) = self.now {
            let mut w = close(now);
            if self.quiet_ms >= STALL_MS && self.quiet_sent > 0 {
                stall(&mut w, self.quiet_ms);
            }
            windows.push(w);
            // The unfinished second must not make the text longer than the parser takes.
            if windows.len() > COARSE + FINE {
                windows.remove(0);
            }
        }
        Report { windows }
    }
}

fn stall(w: &mut Window, ms: u32) {
    w.stalls = w.stalls.saturating_add(1);
    w.stall_ms = w.stall_ms.saturating_add(ms);
    w.longest_stall_ms = w.longest_stall_ms.max(ms);
}

fn close((mut w, rtt, rate): (Window, u64, u64)) -> Window {
    if w.samples > 0 {
        w.rtt_ms = small(rtt / u64::from(w.samples));
        w.rate_kbs = small(rate / u64::from(w.samples));
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_window_holds_numbers_and_a_route_only() {
        // Taking it apart names every field: a new one stops this from compiling until
        // somebody has thought about whether it could hold something private.
        let Window {
            from_s,
            secs,
            route,
            samples,
            rtt_ms,
            rtt_max_ms,
            floor_ms,
            jitter_ms,
            sent,
            lost,
            burst_lost,
            bursts,
            worst_loss,
            received,
            repair_kb,
            dropped,
            rebuilt,
            queue_kb,
            rate_kbs,
            stalls,
            stall_ms,
            longest_stall_ms,
            paths,
        } = Window::default();
        let _: [u32; 22] = [
            from_s,
            secs,
            samples,
            rtt_ms,
            rtt_max_ms,
            floor_ms,
            jitter_ms,
            sent,
            lost,
            burst_lost,
            bursts,
            worst_loss,
            received,
            repair_kb,
            dropped,
            rebuilt,
            queue_kb,
            rate_kbs,
            stalls,
            stall_ms,
            longest_stall_ms,
            paths,
        ];
        let _: Route = route;
    }

    #[test]
    fn a_call_of_any_length_takes_the_same_memory_and_loses_no_packets() {
        let mut recorder = Recorder::new();
        let mut stats = Stats::default();
        let hours = 30 * 3600;
        for s in 0..hours {
            stats.packets_sent += 50;
            stats.packets_lost += 1;
            stats.packets_received += 50;
            stats.smoothed_rtt = Some(at(40));
            recorder.sample(at(s * 1000), &stats, Route::Lan);
        }
        assert!(recorder.old.capacity() <= COARSE && recorder.fine.capacity() < 2 * FINE);
        let report = recorder.report();
        assert!(report.windows.len() <= COARSE + FINE);
        let lost: u64 = report.windows.iter().map(|w| u64::from(w.lost)).sum();
        // The first sample is only the starting point.
        assert_eq!(lost, hours - 1);
        assert_eq!(report.windows[0].from_s, 0);
        let mut next = 0;
        for w in &report.windows {
            assert_eq!(w.from_s, next, "no hole and no overlap");
            next += w.secs;
            assert_eq!(w.rtt_ms, 40);
        }
        assert_eq!(u64::from(next), hours);
    }

    /// `cargo test --release -p velark-report -- --ignored --nocapture cost`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn cost() {
        let mut recorder = Recorder::new();
        let mut stats = Stats::default();
        let samples = 4_000_000u32;
        let start = std::time::Instant::now();
        for i in 0..samples {
            stats.packets_sent += 25;
            stats.packets_lost += u64::from(i % 17 == 0) * 4;
            stats.packets_received += 25;
            stats.smoothed_rtt = Some(at(40));
            stats.min_rtt = Some(at(35));
            let when = at(u64::from(i) * 250);
            recorder.sample(when, std::hint::black_box(&stats), Route::Lan);
        }
        let each = start.elapsed().as_nanos() as f64 / f64::from(samples);
        let report = recorder.report();
        let start = std::time::Instant::now();
        let text = report.to_text();
        let found = explain(&report).len();
        println!(
            "{each:.1} ns a sample, {} bytes of windows, report {} bytes and {found} findings \
             in {:?}",
            (COARSE + FINE) * std::mem::size_of::<Window>(),
            text.len(),
            start.elapsed()
        );
    }

    #[test]
    fn silence_counts_only_while_something_was_sent() {
        let mut recorder = Recorder::new();
        let mut stats = Stats::default();
        let mut run = |from: u64, to: u64, sends: u64, comes: u64| {
            for i in from..to {
                stats.packets_sent += sends;
                stats.packets_received += comes;
                recorder.sample(at(i * 250), &stats, Route::Direct);
            }
            recorder
                .report()
                .windows
                .iter()
                .map(|w| w.stalls)
                .sum::<u32>()
        };
        assert_eq!(run(0, 40, 5, 5), 0);
        assert_eq!(run(40, 80, 0, 0), 0, "idle");
        assert_eq!(run(80, 90, 5, 5), 0);
        assert_eq!(run(90, 91, 5, 0), 0, "too short");
        assert_eq!(run(91, 100, 5, 5), 0);
        assert_eq!(run(100, 108, 5, 0), 1, "told while it lasts");
        assert_eq!(run(108, 120, 5, 5), 1, "and once");
        let longest = recorder
            .report()
            .windows
            .iter()
            .map(|w| w.longest_stall_ms)
            .max();
        assert_eq!(longest, Some(2000));
    }
}
