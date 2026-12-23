// Shared only by the tests. The inputs are checked-in hex, never peer data.
pub(crate) fn hex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2));
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

pub(crate) struct Packet {
    pub pn: u64,
    pub frames: Vec<u8>,
    pub wire: Vec<u8>,
}

pub(crate) fn packets() -> ([u8; 32], [u8; 32], Vec<Packet>) {
    let mut lines = include_str!("../vectors/data.txt").lines();
    let split = hex(lines.next().unwrap()).try_into().unwrap();
    let hash = hex(lines.next().unwrap()).try_into().unwrap();
    let packets: Vec<_> = lines
        .map(|line| {
            let mut fields = line.split_whitespace();
            let pn = u64::from_str_radix(fields.next().unwrap(), 16).unwrap();
            let frames = hex(fields.next().unwrap());
            let wire = hex(fields.next().unwrap());
            assert_eq!(fields.next(), None);
            Packet { pn, frames, wire }
        })
        .collect();
    assert_eq!(packets.len(), 3);
    (split, hash, packets)
}
