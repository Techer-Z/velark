use std::time::{Duration, Instant};
use velark::{queue::*, wire::*};
fn item(ch: u8, now: Instant) -> Pending {
    Pending::new(
        ch,
        Mode::Unordered,
        Priority::Video,
        now + Duration::from_secs(1),
        b"ok",
    )
    .unwrap()
}
#[test]
fn size() {
    assert_eq!(item(2, Instant::now()).payload(), b"ok");
    assert!(
        Pending::new(
            0,
            Mode::Latest,
            Priority::Interactive,
            Instant::now(),
            &[0; MAX_PAYLOAD + 1]
        )
        .is_none()
    );
}
#[test]
fn budgets() {
    let n = Instant::now();
    for (slots, bytes) in [(1, 10), (10, 3)] {
        let mut q = Queue::new(slots, bytes);
        assert_eq!(q.push(item(1, n), n), Admission::Queued);
        assert_eq!(q.push(item(2, n), n), Admission::Full);
        assert_eq!(q.bytes(), 2);
    }
}
#[test]
fn release() {
    let n = Instant::now();
    let mut q = Queue::new(1, 2);
    let p = item(1, n);
    let end = p.deadline;
    q.push(p, n);
    assert_eq!(q.push(item(2, end), end), Admission::Queued);
    assert_eq!(q.expire(end), 0);
    assert_eq!(q.push(item(3, n), end), Admission::Expired);
}
#[test]
fn replacement() {
    let n = Instant::now();
    let mut q = Queue::new(1, 2);
    let mut p = item(1, n);
    p.mode = Mode::Latest;
    q.push(p.clone(), n);
    assert_eq!(q.push(p.clone(), n), Admission::Replaced);
    let large = Pending::new(1, p.mode, p.priority, p.deadline, b"big").unwrap();
    assert_eq!(q.push(large, n), Admission::Full);
    assert_eq!((q.depth(), q.bytes()), (1, 2));
}
#[test]
fn order() {
    let n = Instant::now();
    let mut q = Queue::new(8, 16);
    let mut a = item(1, n);
    a.deadline += Duration::from_millis(1);
    q.push(a, n);
    q.push(item(2, n), n);
    let mut b = item(3, n);
    b.priority = Priority::Interactive;
    q.push(b, n);
    for ch in [3, 2, 1] {
        assert_eq!(q.pop(n).unwrap().channel, ch)
    }
    assert_eq!(q.bytes(), 0);
}
#[test]
fn cancel() {
    let n = Instant::now();
    let mut q = Queue::new(4, 10);
    for ch in [3, 4, 3] {
        q.push(item(ch, n), n);
    }
    assert_eq!(q.cancel(3), 2);
    assert_eq!(q.bytes(), 2);
    assert_eq!(q.pop(n).unwrap().channel, 4);
}
#[test]
fn deadline() {
    let n = Instant::now();
    let mut q = Queue::new(3, 6);
    let mut p = item(2, n);
    p.priority = Priority::Interactive;
    p.deadline += Duration::from_millis(1);
    q.push(p, n);
    q.push(item(1, n), n);
    assert_eq!(q.select(n, Policy::Deadline).unwrap().channel, 1);
}
#[test]
fn pacing() {
    let n = Instant::now();
    let mut p = Pacer::new(100, 10, n).unwrap();
    assert!(p.allow(10, n));
    assert!(!p.allow(1, n));
    let t = n + Duration::from_millis(10);
    assert!(p.allow(1, t));
    assert!(!p.allow(1, n));
    assert!(!p.allow(1, t));
}
#[test]
fn retain() {
    let n = Instant::now();
    let mut q = Queue::new(3, 6);
    let mut p = Pacer::new(100, 8, n).unwrap();
    q.push(item(0, n), n);
    q.push(item(1, n), n);
    assert!(q.take(n, Policy::Priority, Some(&mut p)).unwrap().is_some());
    assert!(q.take(n, Policy::Priority, Some(&mut p)).is_err());
    assert_eq!(q.bytes(), 2);
}
use velark::profile::Profile;
#[test]
fn custom() {
    let p = Profile {
        mode: Mode::Latest,
        priority: Priority::Video,
        lifetime: Duration::from_millis(20),
    };
    let n = Instant::now();
    assert_eq!(p.packet(1, b"v", n).unwrap().deadline, n + p.lifetime);
    assert!(
        Profile {
            lifetime: Duration::ZERO,
            ..p
        }
        .packet(1, b"v", n)
        .is_none()
    );
}
#[test]
fn cursor() {
    let mut q = Queue::new(3, 20);
    let n = Instant::now();
    for (ch, p) in [
        (4, Profile::GAME_STATE),
        (3, Profile::CURSOR),
        (3, Profile::CURSOR),
    ] {
        q.push(p.packet(ch, b"xy", n).unwrap(), n);
    }
    assert_eq!(q.depth(), 2);
    assert_eq!(q.pop(n).unwrap().channel, 3);
}
#[test]
fn voice() {
    let mut q = Queue::new(4, 20);
    let n = Instant::now();
    for (ch, p) in [
        (4, Profile::VIDEO),
        (4, Profile::VIDEO),
        (3, Profile::VOICE),
    ] {
        q.push(p.packet(ch, b"v", n).unwrap(), n);
    }
    assert_eq!(q.depth(), 3);
    assert_eq!(q.pop(n).unwrap().channel, 3);
}
#[test]
fn map() {
    let mut map = velark::profile::Map::default();
    let h = Header {
        channel: 255,
        mode: Mode::Latest,
        sequence: 50,
    };
    assert!(!map.permits(h));
    map.set(255, Some(Profile::GAME_STATE));
    assert!(map.permits(h));
    assert!(!map.permits(Header {
        mode: Mode::Unordered,
        ..h
    }));
    map.set(255, None);
    assert!(!map.permits(h));
}
#[test]
fn wait() {
    let n = Instant::now();
    assert!(Pacer::for_datagrams(100, 100, n).is_none());
    let mut p = Pacer::for_datagrams(1000, 1200, n).unwrap();
    p.allow(1200, n);
    assert_eq!(p.wait_for(200, n), Some(Duration::from_millis(200)));
    assert_eq!(p.wait_for(1201, n), None);
}
#[test]
fn wake() {
    let n = Instant::now();
    let mut q = Queue::new(2, 20);
    let mut p = Pacer::new(1, 10, n).unwrap();
    p.allow(10, n);
    assert!(q.wake_after(n, Policy::Deadline, &mut p).is_none());
    q.push(item(1, n), n);
    assert_eq!(
        q.wake_after(n, Policy::Deadline, &mut p),
        Some(Duration::from_secs(1))
    );
}
#[test]
fn churn() {
    let mut q = Queue::new(32, 1024);
    let start = Instant::now();
    for i in 0..10000u64 {
        let now = start + Duration::from_micros(i * 100);
        let profile = if i % 3 == 0 {
            Profile::VOICE
        } else {
            Profile::GAME_STATE
        };
        let data = [0; 100];
        let ch = (i % 23) as u8;
        q.push(
            profile
                .packet(ch, &data[..(i % 100) as usize], now)
                .unwrap(),
            now,
        );
        if i % 5 == 0 {
            q.cancel(ch);
        }
        if i % 7 == 0 {
            q.pop(now);
        }
        assert!(q.depth() <= 32 && q.bytes() <= 1024);
    }
    q.expire(start + Duration::from_secs(2));
    assert_eq!((q.bytes(), q.depth()), (0, 0));
}
