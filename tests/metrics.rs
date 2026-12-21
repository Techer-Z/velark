use velark::{metrics::*, session::Event, wire::Invalid};
#[test]
fn counters() {
    let mut d = Delivery::default();
    d.observe(&Event::Stale);
    d.observe(&Event::Malformed(Invalid::Mode));
    assert_eq!((d.stale, d.malformed, d.bytes), (1, 1, 0));
}
use std::time::Duration;
#[test]
fn rate() {
    let start = Delivery::default();
    let end = Delivery { bytes: 20, ..start };
    assert_eq!(
        end.bytes_per_second_since(start, Duration::from_millis(100)),
        Some(200.0)
    );
    assert_eq!(end.bytes_per_second_since(start, Duration::ZERO), None);
    assert_eq!(
        start.bytes_per_second_since(end, Duration::from_secs(1)),
        None
    );
}
#[test]
fn percentiles() {
    let mut l = Latencies::new(100);
    assert!(l.report().is_none());
    for n in 0..=100 {
        l.record(Duration::from_millis(n))
    }
    let p = l.report().unwrap();
    assert_eq!(
        (p.p50.as_millis(), p.p95.as_millis(), p.p99.as_millis()),
        (50, 95, 99)
    );
}
#[test]
fn variation() {
    let mut j = Jitter::default();
    let t = Duration::from_millis(20);
    assert_eq!(j.observe(t, t), Duration::ZERO);
    assert_eq!(
        j.observe(t, Duration::from_millis(36)),
        Duration::from_millis(1)
    );
}
#[test]
fn gaps() {
    let mut g = Gaps::default();
    for (n, count) in [(u32::MAX, 0), (1, 1), (0, 1), (1, 1), (4, 3)] {
        assert_eq!(g.observe(n), count)
    }
}
#[test]
fn admission() {
    use velark::queue::Admission::*;
    let mut a = Admissions::default();
    for v in [Queued, Full, Full, Replaced, Expired] {
        a.observe(v)
    }
    assert_eq!((a.full, a.expired, a.queued, a.replaced), (2, 1, 1, 1));
}
#[test]
fn misses() {
    let mut d = Deadlines::default();
    assert_eq!(d.miss_fraction(), None);
    for delay in [
        Some(Duration::ZERO),
        None,
        Some(Duration::from_secs(1)),
        Some(Duration::ZERO),
    ] {
        d.record(delay, Duration::from_secs(1))
    }
    assert_eq!(d.miss_fraction(), Some(0.5));
}
