use velark::media::*;
fn first() -> Chunk<'static> {
    Chunk {
        frame: 42,
        timestamp: 80,
        index: 0,
        count: 2,
        data: b"a",
    }
}
#[test]
fn envelope() {
    assert_eq!(
        first().encode().unwrap(),
        [0, 0, 0, 42, 0, 0, 0, 80, 0, 0, 0, 2, 97]
    );
}
#[test]
fn parse() {
    let mut v = first().encode().unwrap();
    assert_eq!(Chunk::parse(&v), Some(first()));
    for n in 0..v.len() {
        assert!(Chunk::parse(&v[..n]).is_none());
    }
    for count in [0, 257, 65535u16] {
        v[10..12].copy_from_slice(&count.to_be_bytes());
        assert!(Chunk::parse(&v).is_none())
    }
}
#[test]
fn split() {
    assert!(chunks(0, 0, b"x", 12).is_none());
    assert!(chunks(0, 0, &[1; 257], 13).is_none());
    let v: Vec<_> = chunks(42, 80, b"ab", 13).unwrap().collect();
    assert_eq!(v[0], first());
    assert_eq!(v[1].data, b"b");
}
#[test]
fn reorder() {
    let p = first();
    let b = Chunk {
        index: 1,
        data: b"b",
        ..p
    };
    let mut a = Assembly::start(b).unwrap();
    assert_eq!(a.insert(Chunk { timestamp: 0, ..p }), Part::Invalid);
    assert_eq!(a.insert(Chunk { data: b"x", ..b }), Part::Duplicate);
    assert_eq!(a.insert(p), Part::Complete);
    assert_eq!(a.finish().unwrap(), b"ab");
}
#[test]
fn accounting() {
    let mut a = Assembly::start(first()).unwrap();
    a.insert(first());
    assert_eq!(a.buffered(), 1);
    assert!(a.finish().is_none());
}
use std::time::{Duration, Instant};
#[test]
fn loss() {
    let n = Instant::now();
    let ttl = Duration::from_millis(20);
    let mut a = TimedFrame::start(first(), n, ttl).unwrap();
    assert_eq!(a.insert(first(), n + ttl / 2), Some(Part::Duplicate));
    assert_eq!(
        a.insert(
            Chunk {
                index: 1,
                ..first()
            },
            n + ttl
        ),
        None
    );
    assert!(a.finish(n + ttl).is_none());
}
#[test]
fn newest() {
    let n = Instant::now();
    let mut r = Reassembler::new(Duration::from_secs(1));
    let old = Chunk {
        frame: u32::MAX,
        ..first()
    };
    let new = Chunk {
        frame: 0,
        count: 1,
        ..first()
    };
    assert!(r.push(old, n).is_none());
    assert_eq!(r.push(new, n).unwrap().frame, 0);
    assert!(r.push(new, n).is_none());
    assert!(r.push(old, n).is_none());
}
#[test]
fn microphone() {
    let mut c = SampleClock::new(48000, u32::MAX).unwrap();
    assert_eq!(c.duration(480), Duration::from_millis(10));
    c.advance(480);
    assert_eq!(c.advance(480), 479);
}
