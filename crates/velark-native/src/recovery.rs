//! RTT estimation, loss detection, congestion control and pacing (after RFC 9002).
use crate::wire::{ACK_WORDS, Ack, MAX_DATAGRAM};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MTU: u64 = MAX_DATAGRAM as u64;
const INITIAL_WINDOW: u64 = 10 * MTU;
const MIN_WINDOW: u64 = 2 * MTU;
/// Bounds sender bookkeeping for one connection.
pub(crate) const MAX_TRACKED: usize = 1024;
const MAX_WINDOW: u64 = MAX_TRACKED as u64 * MTU;
/// Slots beyond `MAX_TRACKED` reserved for loss probes.
const PROBE_SLOTS: usize = 16;
const REORDER: u64 = 3;
const GRANULARITY: Duration = Duration::from_millis(1);
const INITIAL_RTT: Duration = Duration::from_millis(100);
/// Receivers hold an acknowledgement at most this long.
pub(crate) const MAX_ACK_DELAY: Duration = Duration::from_millis(5);
/// Stop growing the window once this much queueing delay has built up.
const DELAY_TARGET: Duration = Duration::from_millis(25);
const MIN_RTT_WINDOW: Duration = Duration::from_secs(10);
/// Reliable segments one packet can carry.
pub(crate) const MAX_SEGMENTS: usize = 8;

/// Channel slot and low 32 bits of the number of a reliable segment.
pub(crate) type Segment = (u8, u32);

/// Compact on purpose: one of these is written for every packet sent.
#[derive(Clone, Copy, Default)]
pub(crate) struct Segments {
    numbers: [u32; MAX_SEGMENTS],
    channels: [u8; MAX_SEGMENTS],
    len: u8,
}
impl Segments {
    pub fn push(&mut self, (channel, number): Segment) {
        self.channels[self.len as usize] = channel;
        self.numbers[self.len as usize] = number;
        self.len += 1;
    }
    pub fn full(&self) -> bool {
        self.len as usize == MAX_SEGMENTS
    }
    fn is_empty(&self) -> bool {
        self.len == 0
    }
    fn iter(&self) -> impl Iterator<Item = Segment> + '_ {
        let all = self.channels.iter().copied().zip(self.numbers);
        all.take(self.len as usize)
    }
}

struct Packet {
    pn: u64,
    at: Instant,
    bytes: u16,
    in_flight: bool,
    segments: Segments,
}

pub(crate) enum Fate {
    Acked,
    Lost,
}

/// The peer acknowledged a packet that was never sent.
#[derive(Debug)]
pub(crate) struct BogusAck;

pub(crate) struct Recovery {
    /// Grows on demand up to its bound. A small ring stays in the CPU cache.
    sent: VecDeque<Packet>,
    in_flight: u64,
    largest_acked: Option<u64>,
    /// Deliberately skipped number. Acknowledging it proves the peer is guessing.
    pub skipped: Option<u64>,

    srtt: Option<Duration>,
    rttvar: Duration,
    latest: Duration,
    min_rtt: (Duration, Instant),

    window: u64,
    threshold: u64,
    recovering_since: Option<Instant>,
    tokens: f64,
    refilled: Instant,

    last_sent: Instant,
    loss_time: Option<Instant>,
    timeouts: u32,
    /// Packets allowed out regardless of the congestion window.
    pub probes: u8,
    pub lost: u64,
}

impl Recovery {
    pub fn new(now: Instant) -> Self {
        Self {
            sent: VecDeque::new(),
            in_flight: 0,
            largest_acked: None,
            skipped: None,
            srtt: None,
            rttvar: INITIAL_RTT / 2,
            latest: INITIAL_RTT,
            min_rtt: (Duration::MAX, now),
            window: INITIAL_WINDOW,
            threshold: u64::MAX,
            recovering_since: None,
            tokens: INITIAL_WINDOW as f64,
            refilled: now,
            last_sent: now,
            loss_time: None,
            timeouts: 0,
            probes: 0,
            lost: 0,
        }
    }
    pub fn rtt(&self) -> Option<Duration> {
        self.srtt
    }
    pub fn window(&self) -> u64 {
        self.window
    }
    pub fn in_flight(&self) -> u64 {
        self.in_flight
    }

    fn rate(&self) -> f64 {
        let gain = if self.window < self.threshold {
            2.0
        } else {
            1.25
        };
        let srtt = self.srtt.unwrap_or(INITIAL_RTT).as_secs_f64().max(1e-6);
        gain * self.window as f64 / srtt
    }
    /// At least the initial window, or two timer ticks' worth on fast paths.
    fn burst(&self, rate: f64) -> f64 {
        (INITIAL_WINDOW as f64).max((rate * 0.002).min(64.0 * MTU as f64))
    }
    fn has_window(&self) -> bool {
        self.sent.len() < MAX_TRACKED && self.in_flight + MTU <= self.window
    }
    /// Whether an ack-eliciting packet may leave now. Pacing applies only beyond an
    /// initial window in flight, so request and response traffic never waits for it,
    /// even after an RTT spike has lowered the pacing rate.
    pub fn can_send(&mut self, now: Instant) -> bool {
        if !self.has_window() {
            return false;
        }
        if self.in_flight + MTU <= INITIAL_WINDOW {
            return true;
        }
        if self.tokens < MTU as f64 {
            let rate = self.rate();
            let earned = rate * now.saturating_duration_since(self.refilled).as_secs_f64();
            self.tokens = (self.tokens + earned).min(self.burst(rate));
            self.refilled = now;
        }
        self.tokens >= MTU as f64
    }
    pub fn can_probe(&self) -> bool {
        self.probes > 0 && self.sent.len() < MAX_TRACKED + PROBE_SLOTS
    }
    /// When pacing alone holds data back, the time it lets go.
    pub fn pacing_deadline(&self) -> Option<Instant> {
        let short = MTU as f64 - self.tokens;
        (self.has_window() && short > 0.0)
            .then(|| self.refilled + Duration::from_secs_f64(short / self.rate()) + TICK)
    }

    pub fn on_sent(&mut self, now: Instant, pn: u64, bytes: usize, segments: Segments) {
        self.sent.push_back(Packet {
            pn,
            at: now,
            bytes: bytes as u16,
            in_flight: true,
            segments,
        });
        self.in_flight += bytes as u64;
        self.tokens -= bytes as f64;
        if self.tokens < 0.0 {
            // Sent under the initial-window allowance: forfeit credit not yet claimed.
            self.tokens = 0.0;
            self.refilled = now;
        }
        self.last_sent = now;
        self.probes = self.probes.saturating_sub(1);
    }

    pub fn on_ack(
        &mut self,
        now: Instant,
        next_pn: u64,
        ack: &Ack,
        mut fate: impl FnMut(Segment, Fate),
    ) -> Result<(), BogusAck> {
        let last = next_pn.checked_sub(1).ok_or(BogusAck)?;
        // Anything beyond `last` wraps to an impossibly old number.
        let behind = u64::from((last as u32).wrapping_sub(ack.largest));
        let largest = last.checked_sub(behind).ok_or(BogusAck)?;
        let covers = |pn: u64| {
            largest.checked_sub(pn).is_some_and(|d| {
                d < 64 * ACK_WORDS as u64 && ack.words[d as usize / 64] >> (d % 64) & 1 == 1
            })
        };
        if self.skipped.is_some_and(covers) {
            return Err(BogusAck);
        }
        let limited = self.in_flight * 2 >= self.window;
        let (mut bytes, mut newest) = (0, None);
        for p in &mut self.sent {
            if p.pn > largest {
                break;
            }
            if p.in_flight && covers(p.pn) {
                p.in_flight = false;
                self.in_flight -= u64::from(p.bytes);
                if self.recovering_since.is_none_or(|t| p.at > t) {
                    bytes += u64::from(p.bytes);
                }
                newest = Some((p.pn, p.at));
                p.segments.iter().for_each(|s| fate(s, Fate::Acked));
            }
        }
        let Some((pn, at)) = newest else {
            return Ok(());
        };
        if pn == largest {
            let delay = Duration::from_micros(ack.delay_us.into()).min(MAX_ACK_DELAY);
            self.sample(now, now.saturating_duration_since(at), delay);
        }
        self.largest_acked = self.largest_acked.max(Some(pn));
        self.timeouts = 0;
        self.probes = 0;
        self.detect(now, |s| fate(s, Fate::Lost));
        let reduced = self.recovering_since == Some(now);
        if limited && !reduced {
            self.grow(bytes);
        }
        Ok(())
    }

    fn sample(&mut self, now: Instant, rtt: Duration, ack_delay: Duration) {
        self.latest = rtt;
        if rtt <= self.min_rtt.0 || now.saturating_duration_since(self.min_rtt.1) >= MIN_RTT_WINDOW
        {
            self.min_rtt = (rtt, now);
        }
        let adjusted = if rtt >= self.min_rtt.0 + ack_delay {
            rtt - ack_delay
        } else {
            rtt
        };
        self.srtt = Some(match self.srtt {
            None => {
                self.rttvar = adjusted / 2;
                adjusted
            }
            Some(s) => {
                self.rttvar = (self.rttvar * 3 + s.abs_diff(adjusted)) / 4;
                (s * 7 + adjusted) / 8
            }
        });
    }

    fn grow(&mut self, bytes: u64) {
        let queueing = self.latest.saturating_sub(self.min_rtt.0);
        if queueing > DELAY_TARGET + MAX_ACK_DELAY {
            // Standing queue: hold here rather than fill the bottleneck buffer.
            self.threshold = self.threshold.min(self.window);
            return;
        }
        self.window += if self.window < self.threshold {
            bytes
        } else {
            MTU * bytes / self.window
        };
        self.window = self.window.min(MAX_WINDOW);
    }

    fn detect(&mut self, now: Instant, mut lost: impl FnMut(Segment)) {
        self.loss_time = None;
        let Some(largest) = self.largest_acked else {
            return;
        };
        let rtt = self.srtt.unwrap_or(INITIAL_RTT).max(self.latest);
        let wait = (rtt * 9 / 8).max(GRANULARITY);
        let mut newest = None;
        for p in &mut self.sent {
            if p.pn >= largest {
                break;
            }
            if !p.in_flight {
                continue;
            }
            if p.pn + REORDER <= largest || now.saturating_duration_since(p.at) >= wait {
                p.in_flight = false;
                self.in_flight -= u64::from(p.bytes);
                self.lost += 1;
                newest = Some(p.at);
                p.segments.iter().for_each(&mut lost);
            } else if self.loss_time.is_none() {
                self.loss_time = Some(p.at + wait);
            }
        }
        while self.sent.front().is_some_and(|p| !p.in_flight) {
            self.sent.pop_front();
        }
        if let Some(at) = newest
            && self.recovering_since.is_none_or(|t| at > t)
        {
            self.recovering_since = Some(now);
            self.window = (self.window / 2).max(MIN_WINDOW);
            self.threshold = self.window;
        }
    }

    fn timeout(&self) -> Duration {
        let base =
            self.srtt.unwrap_or(INITIAL_RTT) + (self.rttvar * 4).max(GRANULARITY) + MAX_ACK_DELAY;
        base * (1 << self.timeouts.min(6))
    }
    pub fn deadline(&self) -> Option<Instant> {
        (self.in_flight > 0).then(|| {
            self.loss_time
                .unwrap_or_else(|| self.last_sent + self.timeout())
        })
    }
    /// Run expired timers. `lost` receives segments to retransmit, including
    /// those re-offered as a tail-loss probe.
    pub fn on_timeout(&mut self, now: Instant, mut lost: impl FnMut(Segment)) {
        if self.deadline().is_none_or(|t| t > now) {
            return;
        }
        if self.loss_time.is_some() {
            return self.detect(now, lost);
        }
        self.timeouts += 1;
        self.probes = 1;
        self.last_sent = now;
        if self.timeouts >= 3 {
            self.window = MIN_WINDOW;
            self.recovering_since = Some(now);
        }
        let oldest = self
            .sent
            .iter()
            .find(|p| p.in_flight && !p.segments.is_empty());
        if let Some(p) = oldest {
            p.segments.iter().for_each(&mut lost);
        }
    }
}

impl Recovery {
    /// The path to the peer changed. Whatever was in flight cannot be counted on,
    /// which says nothing about congestion. `lost` receives segments to send again.
    /// A different network also needs fresh RTT and window estimates.
    pub fn on_path_change(
        &mut self,
        now: Instant,
        new_network: bool,
        mut lost: impl FnMut(Segment),
    ) {
        for p in self.sent.drain(..).filter(|p| p.in_flight) {
            p.segments.iter().for_each(&mut lost);
        }
        self.in_flight = 0;
        self.loss_time = None;
        self.timeouts = 0;
        self.probes = 0;
        if new_network {
            *self = Self {
                sent: std::mem::take(&mut self.sent),
                largest_acked: self.largest_acked,
                skipped: self.skipped,
                lost: self.lost,
                ..Self::new(now)
            };
        }
    }
}

/// Avoids a zero-length wait when rounding pacing deadlines.
const TICK: Duration = Duration::from_micros(1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_rtt_spike_does_not_pace_request_response_traffic() {
        let mut now = Instant::now();
        let mut r = Recovery::new(now);
        for pn in 0..200 {
            assert!(r.can_send(now), "packet {pn}");
            send(&mut r, now, pn);
            now += Duration::from_micros(if pn == 0 { 200_000 } else { 40 });
            r.on_ack(now, pn + 1, &ack(pn as u32, 1), |_, _| {})
                .unwrap();
        }
    }

    fn ack(largest: u32, bits: u64) -> Ack {
        Ack {
            largest,
            delay_us: 0,
            words: [bits, 0, 0, 0],
            len: 1,
        }
    }
    fn send(r: &mut Recovery, now: Instant, pn: u64) {
        let mut s = Segments::default();
        s.push((0, pn as u32));
        r.on_sent(now, pn, MAX_DATAGRAM, s);
    }

    #[test]
    fn detects_loss_by_reordering_and_halves_once() {
        let t = Instant::now();
        let mut r = Recovery::new(t);
        (0..8).for_each(|pn| send(&mut r, t, pn));
        let (mut a, mut l) = (vec![], vec![]);
        let later = t + Duration::from_millis(50);
        r.on_ack(later, 8, &ack(7, 0b11), |s, fate| match fate {
            Fate::Acked => a.push(s.1),
            Fate::Lost => l.push(s.1),
        })
        .unwrap();
        assert_eq!((a, l), (vec![6, 7], vec![0, 1, 2, 3, 4]));
        assert_eq!(r.window, INITIAL_WINDOW / 2);
        assert_eq!(r.rtt(), Some(Duration::from_millis(50)));
        // Packet 5 is within the reordering threshold and waits for the timer.
        let at = r.deadline().unwrap();
        let mut l = vec![];
        r.on_timeout(at, |s| l.push(s.1));
        assert_eq!((l, r.in_flight()), (vec![5], 0));
        assert_eq!(r.window, INITIAL_WINDOW / 2);
        assert!(r.sent.is_empty() && r.deadline().is_none());
    }

    #[test]
    fn rejects_acks_for_unsent_packets() {
        let t = Instant::now();
        let mut r = Recovery::new(t);
        assert!(r.on_ack(t, 0, &ack(0, 1), |_, _| {}).is_err());
        send(&mut r, t, 0);
        r.skipped = Some(1);
        send(&mut r, t, 2);
        assert!(r.on_ack(t, 3, &ack(3, 1), |_, _| {}).is_err());
        assert!(r.on_ack(t, 3, &ack(2, 0b111), |_, _| {}).is_err());
        assert_eq!(r.in_flight(), 2 * MTU);
        assert!(r.on_ack(t, 3, &ack(2, 0b101), |_, _| {}).is_ok());
        assert_eq!(r.in_flight(), 0);
    }

    #[test]
    fn window_and_pacing_limit_a_bulk_sender() {
        let t = Instant::now();
        let mut r = Recovery::new(t);
        let mut pn = 0;
        while r.can_send(t) {
            send(&mut r, t, pn);
            pn += 1;
        }
        assert_eq!(pn, 10);
        let later = t + Duration::from_millis(100);
        r.on_ack(later, 10, &ack(9, 0x3ff), |_, _| {}).unwrap();
        assert_eq!(r.window(), 2 * INITIAL_WINDOW);
        while r.can_send(later) {
            send(&mut r, later, pn);
            pn += 1;
        }
        // Window allows 20 but pacing only releases one burst.
        assert_eq!(pn, 20);
        let next = r.pacing_deadline().unwrap();
        assert!(next > later && r.can_send(next));
    }

    #[test]
    fn repeated_timeouts_probe_with_backoff_and_collapse() {
        let t = Instant::now();
        let mut r = Recovery::new(t);
        send(&mut r, t, 0);
        let mut gap = Duration::ZERO;
        let mut now = t;
        for _ in 0..3 {
            let at = r.deadline().unwrap();
            assert!(at - now > gap);
            gap = at - now;
            now = at;
            let mut offered = 0;
            r.on_timeout(now, |_| offered += 1);
            assert_eq!(offered, 1);
            assert!(r.can_probe());
        }
        assert_eq!(r.window(), MIN_WINDOW);
    }
}
