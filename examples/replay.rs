//! Deterministic application trace. No sockets, threads or wall-clock sleeps.
use std::time::Duration;
use velark::{
    metrics::Latencies,
    profile::{Map, Profile},
    session::Decoder,
    wire::{Mode, Sequencer},
};
const FRAMES: u32 = 1000;
const STEP_US: u64 = 5000;
const QUEUE_US: u64 = 30_000;

#[derive(Clone, Copy)]
struct Link {
    bytes_per_second: std::num::NonZeroU32,
    burst_loss: bool,
    jitter: bool,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Stats {
    queue_drop: usize,
    link_loss: usize,
    stale: usize,
    late: usize,
    useful: usize,
    p99_us: Option<u128>,
}

fn replay(link: Link) -> Stats {
    let mut stats = Stats::default();
    let mut seq = Sequencer::default();
    let mut arrivals = Vec::with_capacity(FRAMES as usize);
    let mut free_at = 0u64;
    let mut bytes = Vec::new();
    let mut map = Map::default();
    map.set(1, Some(Profile::GAME_STATE));
    map.set(3, Some(Profile::VOICE));
    let mut decoder = Decoder::default();
    let mut latencies = Latencies::new(FRAMES as usize);

    for id in 0..FRAMES {
        let sent = u64::from(id) * STEP_US;
        let (ch, mode, size) = if id % 2 == 0 {
            (1, Mode::Latest, 128)
        } else {
            (3, Mode::Unordered, 480)
        };
        let h = seq.next(ch, mode);
        h.write(&[0; 480][..size], &mut bytes).unwrap();
        let service =
            (bytes.len() as u64 * 1_000_000).div_ceil(u64::from(link.bytes_per_second.get()));
        let finish = free_at.max(sent) + service;
        if finish - sent > QUEUE_US {
            stats.queue_drop += 1;
            continue;
        }
        free_at = finish;
        // Loss occurs after occupying link capacity, in a five-packet burst.
        if link.burst_loss && id % 100 < 5 {
            stats.link_loss += 1;
            continue;
        }
        let delay = if link.jitter {
            match id % 16 {
                6 => 35_000,
                9 => 55_000,
                _ => u64::from(id % 5) * 700,
            }
        } else {
            0
        };
        arrivals.push((
            finish + 5_000 + delay,
            id,
            sent,
            bytes::Bytes::copy_from_slice(&bytes),
        ));
    }
    arrivals.sort_unstable_by_key(|&(arrival, id, _, _)| (arrival, id));
    for (arrival, _, sent, raw) in arrivals {
        let Some(m) = decoder.checked(raw, &map).expect("locally generated frame") else {
            stats.stale += 1;
            continue;
        };
        let delay = Duration::from_micros(arrival - sent);
        latencies.record(delay);
        if delay >= map.get(m.header.channel).unwrap().lifetime {
            stats.late += 1
        } else {
            stats.useful += 1
        }
    }
    stats.p99_us = latencies.report().map(|p| p.p99.as_micros());
    stats
}

fn scenarios() -> [(&'static str, Link); 3] {
    let clear = Link {
        bytes_per_second: 1_000_000.try_into().unwrap(),
        burst_loss: false,
        jitter: false,
    };
    let jitter = Link {
        burst_loss: true,
        jitter: true,
        ..clear
    };
    [
        ("clear", clear),
        ("jitter_loss", jitter),
        (
            "bottleneck",
            Link {
                bytes_per_second: 40_000.try_into().unwrap(),
                ..jitter
            },
        ),
    ]
}

fn main() {
    println!("scenario,offered,queue_drop,link_loss,stale,late,useful,accepted_p99_us");
    for (name, link) in scenarios() {
        let s = replay(link);
        let p99 = s.p99_us.map(|x| x.to_string()).unwrap_or_default();
        println!(
            "{name},{FRAMES},{},{},{},{},{},{p99}",
            s.queue_drop, s.link_loss, s.stale, s.late, s.useful
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clean_baseline() {
        let s = replay(scenarios()[0].1);
        assert_eq!(
            s,
            Stats {
                useful: 1000,
                p99_us: Some(5486),
                ..Stats::default()
            }
        );
    }
    #[test]
    fn conservation_and_repeatability() {
        for (_, link) in scenarios() {
            let s = replay(link);
            assert_eq!(s, replay(link));
            assert_eq!(
                s.useful + s.late + s.stale + s.link_loss + s.queue_drop,
                FRAMES as usize
            );
        }
    }
    #[test]
    fn reorder_and_loss() {
        let s = replay(scenarios()[1].1);
        assert_eq!(s.link_loss, 50);
        assert_eq!(s.queue_drop, 0);
        assert!(s.stale > 0 && s.late > 0 && s.useful > 0);
        let capped = replay(scenarios()[2].1);
        assert!(capped.queue_drop > 0 && capped.useful < s.useful);
    }
    #[test]
    fn no_delivery_has_no_percentile() {
        let s = replay(Link {
            bytes_per_second: 1.try_into().unwrap(),
            ..scenarios()[0].1
        });
        assert_eq!(s.queue_drop, 1000);
        assert_eq!(s.p99_us, None);
    }
}
