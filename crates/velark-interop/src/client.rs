use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use ring::{aead, hmac};

type Bytes = Vec<u8>;
type Key = [u8; 32];
const MTU: usize = 1200;
const EPOCH: u64 = 1 << 20;

// Fixed dial and ephemeral key for reproducible test transcripts only.
const PREFIX: &[u8; 16] = b"\x01VN\x03test01234567";
pub(super) const PRIVATE: Key = [11; 32];
pub(super) const EPHEMERAL: Key = [22; 32];

/// One ordinary client handshake with a reusable INIT datagram.
pub(super) struct Dial {
    pub init: [u8; MTU],
    noise: snow::HandshakeState,
}

impl Dial {
    pub fn new(server: Key) -> Self {
        let prologue = [b"velark-native/2".as_slice(), PREFIX].concat();
        let mut noise = snow::Builder::new("Noise_IK_25519_ChaChaPoly_BLAKE2s".parse().unwrap())
            .local_private_key(&PRIVATE)
            .unwrap()
            .remote_public_key(&server)
            .unwrap()
            .fixed_ephemeral_key_for_testing_only(&EPHEMERAL)
            .prologue(&prologue)
            .unwrap()
            .build_initiator()
            .unwrap();
        let mut init = [0; MTU];
        init[..16].copy_from_slice(PREFIX);
        assert_eq!(noise.write_message(&[], &mut init[52..]).unwrap(), 96);
        Self { init, noise }
    }

    /// Install a matching challenge without changing the Noise transcript.
    pub fn cookie(&mut self, packet: &[u8]) -> Option<()> {
        if packet.len() != 49 || packet[0] != 2 || packet[1..13] != PREFIX[4..] {
            return None;
        }
        self.init[16..52].copy_from_slice(&packet[13..]);
        Some(())
    }

    /// Authenticate RESPONSE and switch to the two directional secrets.
    pub fn finish(mut self, packet: &[u8]) -> Option<Client> {
        if packet.len() != 57 || packet[0] != 3 || packet[1..5] != PREFIX[4..8] {
            return None;
        }
        let mut server = [0; 4];
        if self.noise.read_message(&packet[5..], &mut server).ok()? != 4 {
            return None;
        }
        let (tx, rx) = self.noise.dangerously_get_raw_split();
        let hash = self.noise.get_handshake_hash();
        Some(Client {
            server,
            tx: Traffic::new(&tx, hash),
            rx: Traffic::new(&rx, hash),
            ..Client::default()
        })
    }
}

// All HKDF outputs fit in the first SHA-256 block.
fn expand(key: &Key, label: &[u8], context: &[u8]) -> Key {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let input = [b"velark-native/1 ", label, context, &[1]].concat();
    hmac::sign(&key, &input).as_ref().try_into().unwrap()
}

#[derive(Default)]
struct Traffic {
    secret: Key,
    epoch: u64,
}

impl Traffic {
    fn new(split: &Key, hash: &[u8]) -> Self {
        Self {
            secret: expand(split, b"traffic", hash),
            epoch: 0,
        }
    }

    fn next(&self) -> Self {
        Self {
            secret: expand(&self.secret, b"update", &[]),
            epoch: self.epoch + 1,
        }
    }

    fn cipher(&self, pn: u64) -> (aead::LessSafeKey, aead::Nonce) {
        let key = expand(&self.secret, b"key", &[]);
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key).unwrap();
        let mut iv = [0; 12];
        iv.copy_from_slice(&expand(&self.secret, b"iv", &[])[..12]);
        for (byte, mask) in iv[4..].iter_mut().zip(pn.to_be_bytes()) {
            *byte ^= mask;
        }
        (
            aead::LessSafeKey::new(key),
            aead::Nonce::assume_unique_for_key(iv),
        )
    }
}

fn take<const N: usize>(input: &mut &[u8]) -> Option<[u8; N]> {
    let (head, tail) = input.split_first_chunk()?;
    *input = tail;
    Some(*head)
}

fn number(input: &mut &[u8], short: bool, expected: u64) -> Option<u64> {
    let delta = if short {
        u16::from_be_bytes(take(input)?).wrapping_sub(expected as u16) as i16 as i64
    } else {
        u32::from_be_bytes(take(input)?).wrapping_sub(expected as u32) as i32 as i64
    };
    expected.checked_add_signed(delta)
}

#[derive(Default)]
struct Window(BTreeSet<u64>);

impl Window {
    fn expected(&self) -> u64 {
        self.0.last().map_or(0, |n| n + 1)
    }

    fn fresh(&self, n: u64) -> bool {
        n >= self.expected().saturating_sub(960) && !self.0.contains(&n)
    }

    fn insert(&mut self, n: u64) {
        self.0.insert(n);
        let floor = self.expected().saturating_sub(960);
        while self.0.first().is_some_and(|&x| x < floor) {
            self.0.pop_first();
        }
    }

    fn ack(&self, long: bool) -> Option<Bytes> {
        let &high = self.0.last()?;
        let mut words = [0u64; 4];
        for &n in self.0.range(high.saturating_sub(255)..) {
            let i = (high - n) as usize;
            words[i / 64] |= 1 << (i % 64);
        }
        // The harness acknowledges immediately, so delay is zero.
        if long || words[1..] != [0; 3] {
            let mut frame = vec![3];
            frame.extend((high as u32).to_be_bytes());
            frame.extend([0, 0, 0, 0, 4]);
            frame.extend(words.into_iter().flat_map(u64::to_be_bytes));
            Some(frame)
        } else {
            let mut frame = vec![0x43];
            frame.extend((high as u16).to_be_bytes());
            frame.extend([0, 0]);
            frame.extend(words[0].to_le_bytes());
            Some(frame)
        }
    }
}

/// One test session. The caller drives time, retransmission and key changes.
#[derive(Default)]
pub(super) struct Client {
    server: [u8; 4],
    tx: Traffic,
    rx: Traffic,
    previous: Option<(Traffic, Duration)>,
    next: u64,
    confirmed: u64,
    gap: std::ops::Range<u64>,
    packets: Window,
    sent: [u32; 3],
    pending: Option<(Window, Bytes)>,
    incoming: [Window; 2],
    ordered: BTreeMap<u64, Bytes>,
    wanted: u64,
    closed: bool,
}

/// Effects of one authenticated datagram, including any released backlog.
#[derive(Default, Debug)]
pub(super) struct Delivery {
    pub messages: Vec<(u8, Bytes)>,
    pub close: Option<u16>,
    pub ack: bool,
}

impl Client {
    /// Simulate the send key timer firing.
    pub fn rotate(&mut self) {
        self.tx = self.tx.next();
        self.gap = self.next..self.tx.epoch * EPOCH;
        self.next = self.gap.end;
    }

    /// Assign the next packet number and authenticate the complete header.
    pub fn seal(&mut self, frames: &[u8]) -> Bytes {
        assert!(!self.closed && frames.len() <= MTU - 25);
        let pn = self.next;
        self.next += 1;
        if pn / EPOCH > self.tx.epoch {
            self.tx = self.tx.next();
        }
        let short = pn - self.confirmed < 1 << 14;
        let mut header = vec![0x40 | u8::from(short)];
        header.extend(self.server);
        if short {
            header.extend((pn as u16).to_be_bytes());
        } else {
            header.extend((pn as u32).to_be_bytes());
        }
        let (key, nonce) = self.tx.cipher(pn);
        let mut body = frames.to_vec();
        key.seal_in_place_append_tag(nonce, aead::Aad::from(&header), &mut body)
            .unwrap();
        header.extend(body);
        header
    }

    /// Report received packets immediately, optionally forcing a full ACK.
    pub fn acknowledge(&mut self, long: bool) -> Bytes {
        self.seal(&self.packets.ack(long).unwrap())
    }

    /// One outstanding reliable message keeps the test sender simple.
    pub fn send(&mut self, channel: u8, body: &[u8]) -> Bytes {
        assert!((1..=3).contains(&channel) && body.len() <= 1120);
        let n = &mut self.sent[(channel - 1) as usize];
        let mut frame = vec![channel << 4, channel];
        frame.extend(n.to_be_bytes());
        *n = n.wrapping_add(1);
        frame.extend(body);
        if channel == 3 {
            assert!(self.pending.is_none());
            let mut copies = Window::default();
            copies.insert(self.next);
            self.pending = Some((copies, frame.clone()));
        }
        self.seal(&frame)
    }

    /// Retransmit the same segment with a fresh packet number.
    pub fn retry(&mut self) -> Option<Bytes> {
        let (copies, frame) = self.pending.as_mut()?;
        copies.insert(self.next);
        let frame = frame.clone();
        Some(self.seal(&frame))
    }

    /// Send the single terminal CLOSE.
    pub fn close(&mut self, code: u16) -> Bytes {
        let packet = self.seal(&[&[2][..], &code.to_be_bytes()].concat());
        self.closed = true;
        packet
    }

    /// Drop unauthenticated datagrams and end the session on invalid frames.
    pub fn receive(&mut self, now: Duration, packet: &[u8]) -> Option<Delivery> {
        if self.closed || !(23..=MTU).contains(&packet.len()) || packet[1..5] != PREFIX[4..8] {
            return None;
        }
        let short = match packet[0] {
            0x40 => false,
            0x41 => true,
            _ => return None,
        };
        let mut body = &packet[5..];
        let pn = number(&mut body, short, self.packets.expected())?;
        if pn >= 1 << 62 || !self.packets.fresh(pn) {
            return None;
        }
        let epoch = pn / EPOCH;
        let next = (epoch == self.rx.epoch + 1).then(|| self.rx.next());
        let traffic = if epoch == self.rx.epoch {
            &self.rx
        } else if let Some(key) = &next {
            key
        } else {
            let (old, until) = self.previous.as_ref()?;
            if epoch != old.epoch || now >= *until {
                return None;
            }
            old
        };
        let (key, nonce) = traffic.cipher(pn);
        let aad = aead::Aad::from(&packet[..packet.len() - body.len()]);
        let mut buf = body.to_vec();
        let plain = key.open_in_place(nonce, aad, &mut buf).ok()?;
        if let Some(next) = next {
            let old = std::mem::replace(&mut self.rx, next);
            self.previous = Some((old, now.saturating_add(Duration::from_secs(3))));
        }
        self.packets.insert(pn);
        let result = self.frames(plain, self.packets.expected() - pn > 32);
        self.closed = result.as_ref().is_none_or(|r| r.close.is_some());
        result
    }

    fn frames(&mut self, mut input: &[u8], outdated: bool) -> Option<Delivery> {
        let mut out = Delivery::default();
        while !input.is_empty() {
            let [kind] = take(&mut input)?;
            match kind {
                1 | 6 => out.ack = true,
                2 => {
                    out.close = Some(u16::from_be_bytes(take(&mut input)?));
                    break;
                }
                3 | 0x40..=0x43 => self.read_ack(kind, &mut input, outdated)?,
                0x10..=0x3f if kind & 6 == 0 => {
                    out.ack = true;
                    self.message(kind, &mut input, &mut out)?;
                }
                _ => return None,
            }
        }
        Some(out)
    }

    fn read_ack(&mut self, kind: u8, input: &mut &[u8], outdated: bool) -> Option<()> {
        let low = if kind == 3 {
            u32::from_be_bytes(take(input)?) as u64
        } else {
            u16::from_be_bytes(take(input)?) as u64
        };
        let mut words = [0u64; 4];
        if kind == 3 {
            take::<4>(input)?;
            let [count @ 1..=4] = take(input)? else {
                return None;
            };
            for word in &mut words[..count as usize] {
                *word = u64::from_be_bytes(take(input)?);
            }
        } else {
            take::<2>(input)?;
            let (bitmap, rest) = input.split_at_checked(1 << (kind - 0x40))?;
            *input = rest;
            for (i, &b) in bitmap.iter().enumerate() {
                words[0] |= u64::from(b) << (i * 8);
            }
        }
        if kind != 3 && outdated {
            return Some(());
        }
        let mask = if kind == 3 {
            u32::MAX as u64
        } else {
            u16::MAX as u64
        };
        let latest = |end: u64| {
            let last = end.checked_sub(1)?;
            last.checked_sub(last.wrapping_sub(low) & mask)
        };
        let mut high = latest(self.next)?;
        if kind != 3 && self.gap.contains(&high) {
            high = latest(self.gap.start)?;
        }
        if words[0] & 1 == 0 {
            return None;
        }
        self.confirmed = self.confirmed.max(high + 1);
        if let Some((copies, _)) = &self.pending
            && copies.0.range(high.saturating_sub(255)..=high).any(|&pn| {
                let i = (high - pn) as usize;
                words[i / 64] & (1 << (i % 64)) != 0
            })
        {
            self.pending = None;
        }
        Some(())
    }

    fn message(&mut self, kind: u8, input: &mut &[u8], out: &mut Delivery) -> Option<()> {
        let [channel] = take(input)?;
        if channel != kind >> 4 {
            return None;
        }
        let expected = match channel {
            3 => self.wanted,
            _ => self.incoming[(channel - 1) as usize]
                .expected()
                .saturating_sub(1),
        };
        let short = kind & 8 != 0;
        if input.len() < if short { 2 } else { 4 } {
            return None;
        }
        let n = number(input, short, expected);
        let len = if kind & 1 == 0 {
            input.len()
        } else {
            let [first] = take(input)?;
            if first < 128 {
                first as usize
            } else {
                u16::from_be_bytes([first & 127, take::<1>(input)?[0]]) as usize
            }
        };
        if len > if channel == 3 { 1400 } else { 1120 } {
            return None;
        }
        let (bytes, rest) = input.split_at_checked(len)?;
        *input = rest;
        let Some(n) = n else { return Some(()) };
        if n == u64::MAX {
            return None;
        }
        if channel == 3 {
            if n.saturating_sub(self.wanted) >= 64 {
                return None;
            }
            if n >= self.wanted {
                self.ordered.entry(n).or_insert_with(|| bytes.to_vec());
                while let Some(body) = self.ordered.remove(&self.wanted) {
                    out.messages.push((channel, body));
                    self.wanted += 1;
                }
            }
        } else {
            let window = &mut self.incoming[(channel - 1) as usize];
            if window.fresh(n) && (channel == 1 || n >= window.expected()) {
                window.insert(n);
                out.messages.push((channel, bytes.to_vec()));
            }
        }
        Some(())
    }
}

#[test]
fn bounded_frames() {
    let mut client = Client::default();
    for bad in [
        &[0x39, 3, 0, 0, 0xff, 0xff][..],
        &[0x19, 1, 0, 0, 0x80],
        &[0x29, 2, 0, 0, 2, 1],
        &[0x38, 3, 0, 64],
        &[0x38, 0, 0, 0],
        &[0x3a, 3, 0, 0],
        &[0x40, 0, 0, 0, 0],
    ] {
        assert!(client.frames(bad, false).is_none());
    }
    let mut data = vec![0x19, 1, 0, 0, 0x80, 128];
    data.extend([7; 128]);
    data.extend([0x28, 2, 0, 1, 9]);
    assert_eq!(
        client.frames(&data, false).unwrap().messages,
        [(1, vec![7; 128]), (2, vec![9])]
    );
    assert!(client.frames(&data, false).unwrap().messages.is_empty());
    assert!(
        client
            .frames(&[0x28, 2, 0, 0, 8], false)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn ack_holes_and_truncation() {
    let mut client = Client::default();
    client.send(3, b"first");
    client.seal(&[1]);
    assert!(
        client
            .frames(&[3, 0, 0, 0, 1, 0, 0, 0, 0, 255], false)
            .is_none()
    );
    let mut window = Window::default();
    window.insert(1);
    for long in [false, true] {
        let frame = window.ack(long).unwrap();
        for n in 1..frame.len() {
            assert!(client.frames(&frame[..n], false).is_none());
        }
        assert!(!client.frames(&frame, false).unwrap().ack);
        assert!(client.pending.is_some());
    }
    client.retry().unwrap();
    window.insert(0);
    client.frames(&window.ack(true).unwrap(), false).unwrap();
    assert!(client.pending.is_none());
}

#[test]
fn data_vectors() {
    let (split, hash, packets) = crate::vectors::packets();
    let mut tx = Client {
        server: *b"test",
        tx: Traffic::new(&split, &hash),
        ..Client::default()
    };
    let mut rx = Client {
        rx: Traffic::new(&split, &hash),
        // The last packet acknowledges numbers 9 and 0.
        next: 10,
        pending: Some((Window(BTreeSet::from([0])), vec![])),
        ..Client::default()
    };
    for p in packets {
        if p.pn == EPOCH {
            tx.rotate();
        }
        assert_eq!(tx.next, p.pn);
        assert_eq!(tx.seal(&p.frames), p.wire);
        for i in 0..p.wire.len() {
            let mut bad = p.wire.clone();
            bad[i] ^= 1;
            assert!(rx.receive(Duration::ZERO, &bad).is_none());
            assert!(rx.receive(Duration::ZERO, &p.wire[..i]).is_none());
        }
        let got = rx.receive(Duration::ZERO, &p.wire).unwrap();
        match p.pn {
            0 => assert!(got.ack),
            1 => assert_eq!(got.messages, [(1, vec![0xaa]), (3, vec![0xbb])]),
            EPOCH => {
                assert_eq!(got.close, Some(0x1234));
                assert!(rx.pending.is_none());
            }
            _ => panic!("unexpected vector"),
        }
    }
}

#[test]
fn counter_boundaries() {
    let mut w = Window::default();
    w.insert(960);
    assert!(w.fresh(1));
    assert!(!w.fresh(0));
    assert_eq!(number(&mut &[0, 0][..], true, 65535), Some(65536));
    assert_eq!(number(&mut &[0, 0][..], true, 32768), Some(0));
    assert_eq!(
        number(&mut &[0; 4][..], false, u32::MAX.into()),
        Some(1 << 32)
    );

    let mut c = Client::default();
    c.seal(&[1]);
    c.send(3, b"old");
    c.rotate();
    c.seal(&[1]);
    let ack = [0x40, 0, 1, 0, 0, 1];
    c.frames(&ack, true).unwrap();
    assert!(c.pending.is_some());
    c.frames(&ack, false).unwrap();
    assert!(c.pending.is_none());
    assert_eq!(c.confirmed, 2);
}
