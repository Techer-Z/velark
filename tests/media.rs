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
