//! Loss benchmark. Deterministic: simulated time, fixed seeds, fixed keys.
//!
//! `cargo test --release -p velark-native --lib report -- --ignored --nocapture`
//! Set `SIM_SECONDS` for a quicker or longer run (default 120 per seed).
use super::net::*;
use crate::channel::ChannelConfig;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const VOICE: u8 = 1;
const VIDEO: u8 = 2;
const INPUT: u8 = 3;
const EVENT: u8 = 4;
const VOICE_DEADLINE: Duration = Duration::from_millis(150);
const VIDEO_DEADLINE: Duration = Duration::from_millis(200);
/// Traffic before this is sent but not scored, so start-up is excluded.
const WARMUP: Duration = Duration::from_secs(5);

fn channels() -> Vec<ChannelConfig> {
    vec![
        ChannelConfig::latest(INPUT).priority(0),
        ChannelConfig::unordered(VOICE)
            .priority(1)
            .max_age(VOICE_DEADLINE),
        ChannelConfig::reliable(EVENT).priority(2),
        ChannelConfig::unordered(VIDEO)
            .priority(3)
            .max_age(VIDEO_DEADLINE),
    ]
}

#[derive(Default)]
struct Flow {
    sent: u64,
    late: u64,
    lost: u64,
    delays: Vec<Duration>,
}
impl Flow {
    fn add(&mut self, other: Flow) {
        self.sent += other.sent;
        self.late += other.late;
        self.lost += other.lost;
        self.delays.extend(other.delays);
    }
    fn percentile(&mut self, p: f64) -> f64 {
        self.delays.sort_unstable();
        let i = ((self.delays.len() as f64 * p) as usize).min(self.delays.len().max(1) - 1);
        self.delays
            .get(i)
            .map_or(f64::NAN, |d| d.as_secs_f64() * 1e3)
    }
    fn missed(&self) -> f64 {
        100.0 * (self.lost + self.late) as f64 / self.sent as f64
    }
}

#[derive(Default)]
struct Score {
    voice: Flow,
    video: Flow,
    event: Flow,
    /// Age of the newest input state, sampled every 5 ms.
    age: Flow,
    useful: u64,
    wire: u64,
    seconds: f64,
    overflow: u64,
    packets: u64,
    died: u64,
}

/// A remote session: end 0 streams 30 fps video of 3 Mbit/s, end 1 sends input
/// at 60 Hz, both talk at 50 packets/s and exchange 10 reliable events/s.
fn session(link: Link, seed: u64, length: Duration) -> Score {
    let mut net = Net::new(&channels(), link, seed);
    let mut sent: HashMap<(usize, u8, u32), Instant> = HashMap::new();
    let mut count: HashMap<(usize, u8), u32> = HashMap::new();
    let mut score = Score::default();
    let mut newest = [None::<Instant>; 1];
    let mut seen = 0;
    let begin = net.now + WARMUP;
    let end = begin + length;
    let mut wire = 0;
    for tick in 0u32.. {
        let now = net.start + tick * MS;
        if now >= end {
            break;
        }
        if net.run(now).is_err() {
            // The session timed out. Count what was never delivered and stop.
            score.died = 1;
            break;
        }
        if now == begin {
            wire = net.bytes[0] + net.bytes[1];
        }
        let mut say = |net: &mut Net, from: usize, channel, len| {
            let n = count.entry((from, channel)).or_insert(0);
            // A refused send counts as a lost message.
            net.send(from, channel, &numbered(*n, len));
            sent.insert((from, channel, *n), now);
            *n += 1;
        };
        if tick % 17 == 3 {
            say(&mut net, 1, INPUT, 60);
        }
        for from in [0, 1] {
            if tick % 20 == 7 * from as u32 {
                say(&mut net, from, VOICE, 160);
            }
            if tick % 100 == 50 + from as u32 {
                say(&mut net, from, EVENT, 200);
            }
        }
        if tick % 33 == 0 {
            // Every 30th frame is three times larger.
            let base = if tick % 990 == 0 { 34_000 } else { 11_000 };
            let len = base + net.rng.next() as usize % 3000;
            say(&mut net, 0, VIDEO, len);
        }
        if tick % 5 == 0 {
            for m in &net.inbox[0][seen..] {
                if m.channel == INPUT {
                    newest[0] = Some(sent[&(1, INPUT, m.number)]);
                }
            }
            seen = net.inbox[0].len();
            if now >= begin
                && let Some(at) = newest[0]
            {
                score.age.delays.push(now - at);
            }
        }
    }
    score.wire = net.bytes[0] + net.bytes[1] - wire;
    // Let the tail arrive without counting its traffic.
    let _ = net.run(net.now + 14_000 * MS);
    let mut arrived: HashMap<(usize, u8, u32), Instant> = HashMap::new();
    for to in [0, 1] {
        for m in &net.inbox[to] {
            let dup = arrived.insert((to ^ 1, m.channel, m.number), m.at);
            assert!(dup.is_none(), "delivered twice");
            let at = sent[&(to ^ 1, m.channel, m.number)];
            let limit = match m.channel {
                VOICE => VOICE_DEADLINE,
                VIDEO => VIDEO_DEADLINE,
                _ => Duration::MAX,
            };
            if at >= begin && m.at - at <= limit {
                score.useful += m.len as u64;
            }
        }
    }
    for (key, at) in &sent {
        if *at < begin {
            continue;
        }
        let (flow, limit) = match key.1 {
            VOICE => (&mut score.voice, VOICE_DEADLINE),
            VIDEO => (&mut score.video, VIDEO_DEADLINE),
            EVENT => (&mut score.event, Duration::MAX),
            _ => continue,
        };
        flow.sent += 1;
        match arrived.get(key) {
            None => flow.lost += 1,
            Some(t) => {
                flow.late += u64::from(*t - *at > limit);
                flow.delays.push(*t - *at);
            }
        }
    }
    score.seconds = length.as_secs_f64();
    score.overflow = net.overflowed[0] + net.overflowed[1];
    score.packets = net.packets[0] + net.packets[1];
    score
}

fn seconds() -> Duration {
    let s = std::env::var("SIM_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok());
    Duration::from_secs(s.unwrap_or(120))
}

fn row(name: &str, link: Link) {
    let mut all = Score::default();
    for seed in 1..=3 {
        let s = session(link, seed * 101, seconds());
        all.voice.add(s.voice);
        all.video.add(s.video);
        all.event.add(s.event);
        all.age.add(s.age);
        all.useful += s.useful;
        all.wire += s.wire;
        all.seconds += s.seconds;
        all.overflow += s.overflow;
        all.packets += s.packets;
        all.died += s.died;
    }
    println!(
        "| {name} | {} | {:.3} | {:.0} | {:.3} | {:.0} / {:.0} | {:.0} / {:.0} | {:.0} / {:.0} | {} | {:.2} | {:.2} | {:.1} | {} |",
        link.delay.as_millis() * 2,
        all.voice.missed(),
        all.voice.percentile(0.99),
        all.video.missed(),
        all.video.percentile(0.5),
        all.video.percentile(0.99),
        all.age.percentile(0.5),
        all.age.percentile(0.99),
        all.event.percentile(0.5),
        all.event.percentile(0.99),
        all.event.lost,
        all.wire as f64 / all.useful.max(1) as f64,
        all.wire as f64 * 8.0 / all.seconds / 1e6,
        100.0 * all.overflow as f64 / all.packets as f64,
        all.died,
    );
}

fn scenarios() -> Vec<(&'static str, Link)> {
    let clean = Link::clean(Duration::ZERO);
    let random = |p| Link {
        loss: Loss::Random(p),
        ..clean
    };
    let burst = |p, l| Link {
        loss: Loss::Burst(p, l),
        ..clean
    };
    vec![
        ("0 %", clean),
        ("1 %", random(1.0)),
        ("5 %", random(5.0)),
        ("10 %", random(10.0)),
        ("20 %", random(20.0)),
        ("30 %", random(30.0)),
        ("5 % bursts of 3", burst(5.0, 3.0)),
        ("10 % bursts of 8", burst(10.0, 8.0)),
        (
            "30 ms jitter, 1 %",
            Link {
                jitter: 30 * MS,
                ..random(1.0)
            },
        ),
        (
            "8 Mbit/s, 100 ms queue, 5 %",
            Link {
                rate: Some(1e6),
                queue: 100 * MS,
                ..random(5.0)
            },
        ),
        (
            "2 Mbit/s, 200 ms queue",
            Link {
                rate: Some(0.25e6),
                queue: 200 * MS,
                ..clean
            },
        ),
        (
            "2 Mbit/s, 10 ms queue",
            Link {
                rate: Some(0.25e6),
                queue: 10 * MS,
                ..clean
            },
        ),
    ]
}

#[test]
#[ignore = "benchmark"]
fn report_loss() {
    println!(
        "| loss | RTT ms | voice missed % | voice p99 ms | video missed % | video p50/p99 ms | input age p50/p99 ms | event p50/p99 ms | events lost | wire/useful | Mbit/s | overflow % | sessions died |"
    );
    println!("|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|");
    for (name, link) in scenarios() {
        for rtt in [20, 80, 200] {
            let link = Link {
                delay: rtt * MS / 2,
                ..link
            };
            row(name, link);
        }
    }
}

/// Bulk transfer against bulk competitors at one bottleneck of 20 Mbit/s.
#[test]
#[ignore = "benchmark"]
fn report_sharing() {
    println!(
        "| RTT ms | queue ms | loss % | rivals | ours Mbit/s | each rival Mbit/s | our overflow % |"
    );
    println!("|--:|--:|--:|--:|--:|--:|--:|");
    let bulk = [ChannelConfig::reliable(1).window(512).queue_bytes(1 << 20)];
    for rtt in [20, 80] {
        for queue in [5, 30, 200] {
            for (loss, rivals) in [(0.0, 0), (5.0, 0), (0.0, 1), (0.0, 3)] {
                let link = Link {
                    rate: Some(2.5e6),
                    queue: queue * MS,
                    loss: Loss::Random(loss),
                    ..Link::clean(rtt * MS / 2)
                };
                let mut net = Net::new(&bulk, link, 9);
                let sinks: Vec<_> = (0..rivals).map(|_| net.add_reno()).collect();
                let (mut i, total) = (0u32, 40);
                let mut from = (0, vec![0; rivals]);
                for step in 0..total * 100 {
                    while net.send(0, 1, &numbered(i, 1100)) {
                        i += 1;
                    }
                    net.run_for(10 * MS);
                    if step == 1000 {
                        from = (
                            net.inbox[1].len(),
                            sinks.iter().map(|s| net.sunk(*s)).collect(),
                        );
                    }
                }
                let time = (total - 10) as f64;
                let ours: usize = net.inbox[1][from.0..].iter().map(|m| m.len).sum();
                let rival: u64 = sinks
                    .iter()
                    .zip(&from.1)
                    .map(|(s, b)| net.sunk(*s) - b)
                    .sum();
                println!(
                    "| {rtt} | {queue} | {loss} | {rivals} | {:.2} | {:.2} | {:.2} |",
                    ours as f64 * 8e-6 / time,
                    rival as f64 * 8e-6 / time / rivals.max(1) as f64,
                    100.0 * net.overflowed[0] as f64 / net.packets[0] as f64,
                );
            }
        }
    }
}
