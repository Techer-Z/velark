use velark::{metrics::*, session::Event, wire::Invalid};
#[test]
fn counters() {
    let mut d = Delivery::default();
    d.observe(&Event::Stale);
    d.observe(&Event::Malformed(Invalid::Mode));
    assert_eq!((d.stale, d.malformed, d.bytes), (1, 1, 0));
}
