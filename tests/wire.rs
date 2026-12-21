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
