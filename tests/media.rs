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
