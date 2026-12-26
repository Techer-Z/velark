//! Time to seal and to open a message, next to `ring`.
//!
//! `cargo run --release -p velark-sys --example aes`
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use std::{hint::black_box, time::Instant};
use velark_sys::Aes256Gcm;

/// Nanoseconds of the fastest of many short rounds, which others disturbed least.
fn time(mut f: impl FnMut()) -> f64 {
    let round = |f: &mut dyn FnMut()| {
        let start = Instant::now();
        (0..200).for_each(|_| f());
        start.elapsed().as_nanos() as f64 / 200.0
    };
    (0..400).map(|_| round(&mut f)).fold(f64::MAX, f64::min)
}

fn main() {
    let (key, nonce, aad) = ([7; 32], [1; 12], [2; 7]);
    let ours = Aes256Gcm::new(&key);
    let theirs = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).expect("a good key"));
    let nonce_of = || Nonce::assume_unique_for_key(nonce);
    println!("| bytes | seal ns | ring | open ns | ring |\n|--:|--:|--:|--:|--:|");
    for len in [16, 40, 120, 300, 1200, 1430] {
        let mut data = vec![0; len + 16];
        let seal = time(|| {
            black_box(ours.seal(&nonce, black_box(&aad), black_box(&mut data[..len])));
        });
        let ring_seal = time(|| {
            let text = black_box(&mut data[..len]);
            let tag = theirs.seal_in_place_separate_tag(nonce_of(), Aad::from(&aad), text);
            let _ = black_box(tag.expect("short enough"));
        });
        // Opening what was opened before fails, so both get a fresh copy each time.
        data.fill(0);
        let tag = ours.seal(&nonce, &aad, &mut data[..len]);
        data[len..].copy_from_slice(&tag);
        let mut copy = data.clone();
        let open = time(|| {
            copy.copy_from_slice(&data);
            let (body, tag) = copy.split_last_chunk_mut().expect("a tag");
            assert!(ours.open(&nonce, black_box(&aad), body, tag));
        });
        let ring_open = time(|| {
            copy.copy_from_slice(&data);
            let opened = theirs.open_in_place(nonce_of(), Aad::from(black_box(&aad)), &mut copy);
            let _ = black_box(opened.expect("genuine"));
        });
        println!("| {len} | {seal:.0} | {ring_seal:.0} | {open:.0} | {ring_open:.0} |");
    }
    let new = time(|| drop(black_box(Aes256Gcm::new(black_box(&key)))));
    println!("\nA new key takes {new:.0} ns.");
}
