//! Random and damaged input for everything that reads bytes from the network.
//!
//! The seeds are fixed, so a failure repeats. Add input that once failed to `RETAINED`.
use velark::{media::*, session::Decoder, wire::*};

/// Input that is close to a limit or once caused trouble.
const RETAINED: [&[u8]; 9] = [
    &[],
    &[0x10],
    &[0x10, 0, 0, 0, 0],
    &[0x10, 0, 0, 0, 0, 0],
    &[0x11, 255, 255, 255, 255, 255],
    &[0x12, 0, 0, 0, 0, 0, 1],
    // Chunks: no parts, an index past the end, and more parts than allowed.
    &[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 7],
    &[0, 0, 0, 1, 0, 0, 0, 1, 0, 2, 0, 2, 7],
    &[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1, 1, 7],
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
    /// Flip bits, cut or extend.
    fn damage(&mut self, data: &mut Vec<u8>) {
        for _ in 0..=self.below(3) {
            match self.below(4) {
                0 => data.truncate(self.below(data.len() + 1)),
                1 => {
                    let n = self.below(20);
                    data.extend(self.bytes(n));
                }
                _ if data.is_empty() => {}
                // Headers matter most.
                _ => {
                    let at = self.below(data.len().min(20));
                    data[at] ^= 1 << self.below(8);
                }
            }
        }
    }
}

/// Whatever parses must encode to the same bytes, and what does not must fail quietly.
fn read(input: &[u8], decoder: &mut Decoder) {
    if let Ok(frame) = Frame::parse(input) {
        let mut out = vec![];
        frame.header.write(frame.payload, &mut out).unwrap();
        assert_eq!(out, input);
    }
    if let Some(chunk) = Chunk::parse(input) {
        assert_eq!(chunk.encode().unwrap(), input);
    }
    if let Ok(Some(message)) = decoder.decode(input.to_vec().into()) {
        assert_eq!(message.payload, input[HEADER..]);
    }
}

#[test]
fn parsers_take_any_input() {
    let (mut rng, mut decoder) = (Rng(0x5eed), Decoder::default());
    RETAINED.iter().for_each(|r| read(r, &mut decoder));
    for i in 0..60_000u32 {
        let length = [0, 8, 30, MAX_PAYLOAD + 10][i as usize % 4];
        let mut input = rng.bytes(length);
        read(&input, &mut decoder);
        let body = [1, 5, BODY][i as usize % 3];
        input = rng.bytes(body);
        let count = 1 + rng.below(usize::from(MAX_PARTS)) as u16;
        let chunk = Chunk {
            frame: i,
            timestamp: i,
            index: rng.below(count.into()) as u16,
            count,
            data: &input,
        };
        let mut chunk = chunk.encode().unwrap();
        read(&chunk, &mut decoder);
        rng.damage(&mut chunk);
        read(&chunk, &mut decoder);
    }
}
