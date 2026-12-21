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
