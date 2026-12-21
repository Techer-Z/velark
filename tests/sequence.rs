use velark::LatestSequence;
#[test]
fn independent_streams() {
    let (mut a, mut b) = (LatestSequence::default(), LatestSequence::default());
    assert!(a.accept(20) && b.accept(20));
    assert!(a.accept(21) && !b.accept(19));
}
