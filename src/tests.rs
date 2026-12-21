
use super::*;

#[test]
fn accepts_gaps_and_ignores_late_or_duplicate_updates() {
    let mut stream = LatestSequence::default();
    assert!(stream.accept(10));
    assert!(stream.accept(13));
    assert!(!stream.accept(11));
    assert!(!stream.accept(13));
    assert!(stream.accept(14));
}

#[test]
fn handles_counter_wraparound() {
    let mut stream = LatestSequence::default();
    assert!(stream.accept(u32::MAX));
    assert!(stream.accept(0));
    assert!(!stream.accept(u32::MAX));
}

#[test]
fn rejects_ambiguous_jump_without_advancing() {
    let mut stream = LatestSequence::default();
    assert!(stream.accept(0));
    assert!(!stream.accept(1 << 31));
    assert!(stream.accept((1 << 31) - 1));
}
