//! Check the shared DATA vectors with the private native packet codec.
//! Endpoint deliberately has no way to install fixed traffic keys.
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../src/crypto.rs"]
mod crypto;
#[allow(dead_code)]
#[path = "../src/sha256.rs"]
mod sha256;
#[allow(dead_code)]
#[path = "../src/time.rs"]
mod time;
#[path = "../../velark-interop/src/vectors.rs"]
mod vectors;
#[allow(dead_code)]
#[path = "../src/wire.rs"]
mod wire;

#[test]
fn native_data_vectors() {
    let (split, hash, packets) = vectors::packets();
    let start = time::Instant::now();
    let mut tx = crypto::Sealer::new(&split, &hash, start);
    let mut rx = crypto::Opener::new(&split, &hash);
    for mut p in packets {
        let now = if p.pn < 2 {
            start
        } else {
            start + crypto::REKEY_AFTER
        };
        let head = if p.pn < 2 {
            wire::SHORT_HEADER
        } else {
            wire::HEADER
        };
        let end = head + p.frames.len();
        let mut buf = vec![0; end + wire::TAG];
        buf[head..end].copy_from_slice(&p.frames);
        let cid = u32::from_be_bytes(*b"test");
        assert_eq!(
            tx.seal(now, cid, &mut buf, head, end),
            Some((p.pn, p.wire.len()))
        );
        assert_eq!(buf, p.wire);
        let plain = rx.open(now, p.pn, &mut p.wire, head).unwrap();
        assert_eq!(plain, p.frames);
        let mut reader = wire::Reader(plain);
        while !reader.0.is_empty() {
            wire::read_frame(&mut reader).unwrap();
        }
    }
}
