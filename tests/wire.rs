use velark::wire::*;
fn sample() -> Header {
    Header {
        mode: Mode::Latest,
        channel: 3,
        sequence: 0x01020304,
    }
}
#[test]
fn network_order() {
    assert_eq!(sample().encode(), [0x11, 3, 1, 2, 3, 4]);
}
#[test]
fn tags() {
    let mut v = sample().encode();
    assert_eq!(Header::decode(&v), Ok(sample()));
    for n in 0..HEADER {
        assert_eq!(Header::decode(&v[..n]), Err(Invalid::Short));
    }
    for t in 0..=255 {
        v[0] = t;
        assert_eq!(Header::decode(&v).is_ok(), matches!(t, 16 | 17));
    }
}
