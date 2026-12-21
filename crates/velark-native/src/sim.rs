//! Deterministic simulations of two connections over an impaired link.
use crate::{
    channel::{ChannelConfig, Mode},
    connection::{CloseReason, Connection, Fatal, Sent, Tuning},
    handshake::Keys,
    wire::*,
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MS: Duration = Duration::from_millis(1);

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

#[derive(Clone, Copy)]
struct Link {
    delay: Duration,
    jitter: Duration,
    loss: u64,
    duplicate: u64,
    /// Bytes per second, with a drop-tail queue.
    rate: Option<f64>,
    queue: Duration,
}
impl Link {
    fn clean(delay: Duration) -> Self {
        Self {
            delay,
            jitter: Duration::ZERO,
            loss: 0,
            duplicate: 0,
            rate: None,
            queue: Duration::ZERO,
        }
    }
}

struct Net {
    now: Instant,
    ends: [Connection; 2],
    link: Link,
    rng: Rng,
    order: u64,
    flying: BTreeMap<(Instant, u64), (usize, Vec<u8>)>,
    busy: [Instant; 2],
    worst_queue: Duration,
    packets: [u64; 2],
    /// Messages delivered to each end: channel, payload, time.
    inbox: [Vec<(u8, Vec<u8>, Instant)>; 2],
}
impl Net {
    fn new(channels: &[ChannelConfig], link: Link, seed: u64) -> Self {
        let now = Instant::now();
        let end = |send: u8, recv: u8| {
            let keys = Keys {
                send: Zeroizing::new([send; 32]),
                recv: Zeroizing::new([recv; 32]),
                transcript: vec![1],
                remote_cid: 7,
            };
            let tuning = Tuning {
                idle: Duration::from_secs(15),
                keepalive: None,
            };
            Connection::new(now, &keys, channels, tuning, seed)
        };
        Self {
            now,
            ends: [end(1, 2), end(2, 1)],
            link,
            rng: Rng(seed | 1),
            order: 0,
            flying: BTreeMap::new(),
            busy: [now; 2],
            worst_queue: Duration::ZERO,
            packets: [0; 2],
            inbox: [vec![], vec![]],
        }
    }
    fn launch(&mut self, from: usize, packet: &[u8]) {
        self.packets[from] += 1;
        if self.rng.chance(self.link.loss) {
            return;
        }
        let mut leave = self.now;
        if let Some(rate) = self.link.rate {
            let wait = self.busy[from].saturating_duration_since(self.now);
            if wait > self.link.queue {
                return;
            }
            self.worst_queue = self.worst_queue.max(wait);
            leave = self.now + wait + Duration::from_secs_f64(packet.len() as f64 / rate);
            self.busy[from] = leave;
        }
        let copies = 1 + u64::from(self.rng.chance(self.link.duplicate));
        for _ in 0..copies {
            let jitter = match self.link.jitter.as_nanos() as u64 {
                0 => 0,
                j => self.rng.next() % j,
            };
            let at = leave + self.link.delay + Duration::from_nanos(jitter);
            self.order += 1;
            self.flying
                .insert((at, self.order), (1 - from, packet.to_vec()));
        }
    }
    fn flush(&mut self, end: usize) {
        let mut out = [0; MAX_DATAGRAM];
        while let Some(n) = self.ends[end].poll_transmit(self.now, &mut out) {
            self.launch(end, &out[..n]);
        }
    }
    fn send(&mut self, end: usize, channel: u8, payload: &[u8]) -> bool {
        let mut out = [0; MAX_DATAGRAM];
        match self.ends[end].send(self.now, channel, payload, &mut out) {
            Ok(Sent::Datagram(n)) => self.launch(end, &out[..n]),
            Ok(Sent::Queued) => self.flush(end),
            Err(_) => return false,
        }
        true
    }
    /// Advance to `until`, processing packets and timers in order.
    fn run(&mut self, until: Instant) -> Result<(), Fatal> {
        loop {
            let packet = self.flying.keys().next().map(|(t, _)| *t);
            let timers = [0, 1].map(|i| self.ends[i].next_timeout().max(self.now));
            let timer = timers[0].min(timers[1]);
            let next = packet.map_or(timer, |p| p.min(timer));
            if next > until {
                self.now = until;
                return Ok(());
            }
            self.now = next;
            if packet == Some(next) {
                let Some((_, (to, mut bytes))) = self.flying.pop_first() else {
                    continue;
                };
                let inbox = &mut self.inbox[to];
                if let Some(plain) = self.ends[to].open(next, &mut bytes) {
                    self.ends[to].process(next, plain, |c, m| inbox.push((c, m.to_vec(), next)))?;
                }
                self.flush(to);
            } else {
                for i in [0, 1] {
                    if timers[i] <= next {
                        self.ends[i].on_timeout(next)?;
                        self.flush(i);
                    }
                }
            }
        }
    }
    fn run_for(&mut self, d: Duration) {
        self.run(self.now + d).expect("session stays healthy");
    }
}

fn numbered(i: u32, len: usize) -> Vec<u8> {
    let mut v = i.to_be_bytes().to_vec();
    v.resize(len.max(4), i as u8);
    v
}
fn number(m: &[u8]) -> u32 {
    let n = u32::from_be_bytes(m[..4].try_into().unwrap());
    assert!(m[4..].iter().all(|b| *b == n as u8), "payload intact");
    n
}

#[test]
fn every_mode_keeps_its_promise_on_a_terrible_link() {
    let channels = [
        ChannelConfig::unordered(1),
        ChannelConfig::latest(2).priority(0),
        ChannelConfig::reliable(3).window(32),
        ChannelConfig::reliable(4),
    ];
    for seed in 1..=12 {
        let link = Link {
            delay: 20 * MS,
            jitter: 30 * MS,
            loss: 20,
            duplicate: 10,
            rate: None,
            queue: Duration::ZERO,
        };
        let mut net = Net::new(&channels, link, seed * 7919);
        for i in 0..300 {
            for end in [0, 1] {
                for c in 1..=4u8 {
                    let len = (net.rng.next() % if i % 10 == 0 { 9000 } else { 300 }) as usize;
                    assert!(net.send(end, c, &numbered(i, len)));
                }
            }
            net.run_for(10 * MS);
        }
        // Goodput is low at 20 % loss, so allow time but insist on completion.
        let finished = |net: &Net| {
            [0, 1].iter().all(|&e: &usize| {
                net.inbox[e].iter().filter(|m| m.0 >= 3).count() == 600
                    && net.ends[e].stats().bytes_in_flight == 0
            })
        };
        let limit = net.now + Duration::from_secs(120);
        while !finished(&net) && net.now < limit {
            net.run_for(100 * MS);
        }
        for end in [0, 1] {
            let got = |c: u8| -> Vec<u32> {
                net.inbox[end]
                    .iter()
                    .filter(|m| m.0 == c)
                    .map(|m| number(&m.1))
                    .collect()
            };
            let mut unordered = got(1);
            assert!(unordered.len() > 10, "seed {seed}: {}", unordered.len());
            unordered.sort_unstable();
            assert!(unordered.windows(2).all(|w| w[0] < w[1]), "no duplicates");
            let latest = got(2);
            assert!(latest.windows(2).all(|w| w[0] < w[1]), "only newer");
            // Reno spends most of this link at its two-packet minimum window.
            assert!(latest.len() > 10, "seed {seed}: {}", latest.len());
            assert_eq!(got(3), Vec::from_iter(0..300), "seed {seed}");
            assert_eq!(got(4), Vec::from_iter(0..300), "seed {seed}");
            let s = net.ends[end].stats();
            assert_eq!((s.forged, s.bytes_in_flight), (0, 0));
            assert!(s.replayed > 0 && s.packets_lost > 0);
        }
    }
}

#[test]
fn simulations_are_reproducible() {
    let run = || {
        let link = Link {
            loss: 15,
            jitter: 9 * MS,
            ..Link::clean(10 * MS)
        };
        let mut net = Net::new(&[ChannelConfig::reliable(1)], link, 42);
        for i in 0..200 {
            net.send(0, 1, &numbered(i, 2000));
            net.run_for(3 * MS);
        }
        (net.packets, net.inbox[1].len(), net.ends[0].stats())
    };
    assert_eq!(run(), run());
}

#[test]
fn a_gap_on_one_channel_does_not_delay_another() {
    let channels = [ChannelConfig::reliable(1), ChannelConfig::reliable(2)];
    let mut net = Net::new(&channels, Link::clean(10 * MS), 5);
    let start = net.now;
    net.link.loss = 100;
    net.send(0, 1, &numbered(0, 50));
    net.link.loss = 0;
    net.send(0, 1, &numbered(1, 50));
    net.send(0, 2, &numbered(2, 50));
    net.run_for(Duration::from_secs(1));
    let when = |n| {
        let m = net.inbox[1].iter().find(|m| number(&m.1) == n).unwrap();
        m.2 - start
    };
    assert_eq!(when(2), 10 * MS);
    assert!(when(0) > 20 * MS);
    assert_eq!(when(0), when(1));
}

#[test]
fn echo_uses_one_packet_per_message_and_no_waiting() {
    let mut net = Net::new(&[ChannelConfig::latest(1)], Link::clean(MS), 5);
    for i in 0..200u32 {
        net.send(0, 1, &numbered(i, 100));
        net.run_for(MS);
        assert_eq!(number(&net.inbox[1].last().unwrap().1), i);
        net.send(1, 1, &numbered(i, 100));
        net.run_for(MS);
        assert_eq!(number(&net.inbox[0].last().unwrap().1), i);
    }
    assert_eq!(net.packets, [200, 200]);
    assert_eq!(net.ends[0].stats().packets_lost, 0);
}

#[test]
fn bulk_fills_the_link_without_filling_its_buffer() {
    // 20 Mbit/s, 40 ms round trip, half a second of buffer to misuse.
    let link = Link {
        rate: Some(2.5e6),
        queue: 500 * MS,
        ..Link::clean(20 * MS)
    };
    let channels = [
        ChannelConfig::reliable(1).window(512).queue_bytes(1 << 20),
        ChannelConfig::unordered(2).priority(0),
    ];
    let mut net = Net::new(&channels, link, 9);
    let start = net.now;
    let (mut i, mut worst) = (0u32, Duration::ZERO);
    while net.now - start < Duration::from_secs(10) {
        while net.send(0, 1, &numbered(i, 1100)) {
            i += 1;
        }
        let sent = net.now;
        net.send(0, 2, &numbered(i, 100));
        net.run_for(20 * MS);
        let last = net.inbox[1].iter().rev().find(|m| m.0 == 2);
        if let Some(m) = last.filter(|m| m.2 > sent) {
            worst = worst.max(m.2 - sent);
        }
    }
    let bytes: usize = net.inbox[1].iter().map(|m| m.1.len()).sum();
    let share = bytes as f64 / 10.0 / 2.5e6;
    eprintln!(
        "goodput share {share:.3}, worst queue {:?}, worst voice delay {worst:?}",
        net.worst_queue
    );
    assert!(share > 0.85, "goodput {share}");
    assert!(net.worst_queue < 100 * MS, "queue {:?}", net.worst_queue);
}

#[test]
fn sessions_outlive_key_epochs_and_detect_silence() {
    let mut net = Net::new(&[ChannelConfig::reliable(1)], Link::clean(5 * MS), 3);
    for i in 0..700 {
        net.send((i % 2) as usize, 1, &numbered(i, 40));
        net.run_for(Duration::from_secs(1));
    }
    assert_eq!((net.inbox[0].len(), net.inbox[1].len()), (350, 350));
    net.link.loss = 100;
    net.send(0, 1, b"lost");
    let end = net.run(net.now + Duration::from_secs(20));
    assert!(matches!(end, Err(Fatal(CloseReason::Idle))));
}

#[test]
fn authenticated_garbage_never_panics_or_grows_memory() {
    let channels = [
        ChannelConfig::unordered(0).max_message(5000),
        ChannelConfig::latest(1).max_message(5000),
        ChannelConfig::reliable(2).max_message(5000).window(8),
    ];
    let mut rng = Rng(99);
    let (mut rejected, mut accepted) = (0, 0);
    for round in 0..3000 {
        let mut net = Net::new(&channels, Link::clean(MS), round);
        net.send(0, 2, b"in flight");
        for _ in 0..20 {
            let mut plain: Vec<u8> = (0..rng.next() % 60).map(|_| rng.next() as u8).collect();
            if let Some(kind) = plain.first_mut() {
                *kind = [
                    1, 2, 3, 4, 5, 0x10, 0x11, 0x12, 0x13, 0x20, 0x22, 0x30, 0x31, 0x32, *kind,
                ][rng.next() as usize % 15];
            }
            // Bias channel, sequence and counts towards values that get further.
            for (i, b) in plain.iter_mut().enumerate().skip(1) {
                if !rng.chance(30) {
                    *b = if i == 1 || i == 5 { *b % 4 } else { 0 };
                }
            }
            let now = net.now;
            match net.ends[0].process(now, &plain, |_, m| assert!(m.len() <= 5000)) {
                Ok(()) => accepted += 1,
                Err(Fatal(_)) => {
                    rejected += 1;
                    break;
                }
            }
        }
    }
    assert!(rejected > 1000 && accepted > 100, "{rejected} {accepted}");
}

#[test]
fn peers_that_break_channel_rules_are_cut_off() {
    let channels = [
        ChannelConfig::latest(1).max_message(3000),
        ChannelConfig::reliable(2).window(4),
    ];
    let full = [0; MAX_FRAGMENT];
    let data = |mode: Mode, channel, seq, fragment, more, payload| Data {
        mode: mode as u8,
        channel,
        seq,
        fragment,
        more,
        payload,
    };
    let bad = [
        ("mode", data(Mode::Unordered, 1, 0, None, false, b"x")),
        ("channel", data(Mode::Latest, 9, 0, None, false, b"x")),
        ("window", data(Mode::Reliable, 2, 4, None, false, b"x")),
        ("endless", data(Mode::Reliable, 2, 0, None, true, b"")),
        ("index", data(Mode::Latest, 1, 0, Some((2, 2)), false, b"x")),
        (
            "count",
            data(Mode::Latest, 1, 0, Some((0, 4)), false, &full),
        ),
        (
            "single",
            data(Mode::Latest, 1, 0, Some((0, 1)), false, b"x"),
        ),
        ("short", data(Mode::Latest, 1, 0, Some((0, 2)), false, b"x")),
        ("empty", data(Mode::Latest, 1, 0, Some((1, 2)), false, b"")),
    ];
    for (name, frame) in bad {
        let mut net = Net::new(&channels, Link::clean(MS), 1);
        let mut buf = [0; MAX_DATAGRAM];
        let mut w = Writer {
            buf: &mut buf,
            at: 0,
        };
        frame.write(&mut w, false);
        let n = w.at;
        let result = net.ends[0].process(net.now, &buf[..n], |_, _| panic!("{name} delivered"));
        assert!(
            matches!(result, Err(Fatal(CloseReason::Protocol))),
            "{name}"
        );
    }
}

#[test]
fn stale_unreliable_data_is_dropped_locally() {
    let channels = [
        ChannelConfig::latest(1),
        ChannelConfig::unordered(2).max_age(30 * MS),
        ChannelConfig::unordered(3).queue_bytes(70_000),
    ];
    let mut net = Net::new(&channels, Link::clean(50 * MS), 1);
    // Exhaust the initial congestion window so later messages must wait.
    net.send(0, 3, &numbered(0, 60_000));
    for i in 1..=5 {
        net.send(0, 1, &numbered(i, 100));
        net.send(0, 2, &numbered(i, 100));
    }
    net.run_for(Duration::from_secs(2));
    let got = |c| net.inbox[1].iter().filter(|m| m.0 == c).count();
    assert_eq!((got(1), got(2), got(3)), (1, 0, 1));
    let newest = net.inbox[1].iter().find(|m| m.0 == 1).unwrap();
    assert_eq!(number(&newest.1), 5);
    assert_eq!(net.ends[0].stats().messages_dropped, 9);
}
