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
#[test]
fn sizes() {
    let mut v = sample().encode().to_vec();
    assert!(Frame::parse(&v).unwrap().payload.is_empty());
    v.resize(MAX_PAYLOAD + HEADER, 1);
    assert_eq!(Frame::parse(&v).unwrap().payload.len(), MAX_PAYLOAD);
    v.push(2);
    assert_eq!(Frame::parse(&v), Err(Invalid::Oversize));
}
#[test]
fn reuse() {
    let mut v = vec![0; 128];
    sample().write(b"ok", &mut v).unwrap();
    assert_eq!(
        sample().write(&[0; MAX_PAYLOAD + 1], &mut v),
        Err(Invalid::Oversize)
    );
    assert_eq!(Frame::parse(&v).unwrap().payload, b"ok");
}
#[test]
fn admission() {
    let mut c = velark::Channels::default();
    let h = sample();
    assert!(c.admit(h));
    assert!(c.admit(Header {
        mode: Mode::Unordered,
        ..h
    }));
    assert!(!c.admit(h));
}
#[test]
fn counters() {
    let mut s = Sequencer::default();
    for (ch, n) in [(1, 0), (2, 0), (1, 1)] {
        assert_eq!(s.next(ch, Mode::Latest).sequence, n);
    }
}
#[test]
fn decode() {
    let mut d = velark::session::Decoder::default();
    let mut v = vec![];
    sample().write(b"state", &mut v).unwrap();
    let raw = bytes::Bytes::from(v);
    let msg = d.decode(raw.clone()).unwrap().unwrap();
    assert_eq!(msg.payload.as_ptr(), raw[HEADER..].as_ptr());
    assert!(d.decode(raw).unwrap().is_none());
}
#[test]
fn control_sizes() {
    use velark::control::*;
    for n in [0, 1, 255, MAX_RECORD] {
        assert_eq!(length(prefix(n).unwrap()), Some(n))
    }
    assert!(prefix(MAX_RECORD + 1).is_none());
    assert!(length([255, 255]).is_none());
}
#[test]
fn forbidden() {
    use velark::{
        profile::{Map, Profile},
        session::{Decoder, Reject},
    };
    let mut map = Map::default();
    let mut d = Decoder::default();
    let bytes = bytes::Bytes::copy_from_slice(&sample().encode());
    assert!(matches!(
        d.checked(bytes.clone(), &map),
        Err(Reject::Forbidden)
    ));
    map.set(3, Some(Profile::GAME_STATE));
    assert!(d.checked(bytes, &map).unwrap().is_some());
}
#[test]
fn private_payload() {
    let m = velark::session::Message {
        header: sample(),
        payload: bytes::Bytes::from_static(b"private"),
    };
    let s = format!("{m:?}");
    assert!(!s.contains("private"));
    assert!(s.contains("bytes: 7"));
}
#[test]
fn corpus() {
    let mut state = 7u32;
    for len in 0..=MAX_PAYLOAD + HEADER + 8 {
        let mut data = vec![0; len];
        for b in &mut data {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = (state >> 24) as u8;
        }
        if len > 0 && len % 2 == 0 {
            data[0] = 17;
        }
        if let Ok(f) = Frame::parse(&data) {
            let mut out = Vec::new();
            f.header.write(f.payload, &mut out).unwrap();
            assert_eq!(data, out)
        }
        if let Some(c) = velark::media::Chunk::parse(&data) {
            assert_eq!(c.encode().unwrap(), data)
        }
    }
}
