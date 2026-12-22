//! Packet protection. This module owns the send counter, so a nonce cannot repeat.
use crate::time::{Duration, Instant};
use crate::wire::{HEADER, PKT_DATA, TAG};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf,
};
use zeroize::Zeroizing;

/// Each key protects at most 2^20 packets, far below the AES-GCM usage limit.
pub(crate) const EPOCH_BITS: u32 = 20;
/// Keys are also replaced after this much time in use.
pub(crate) const REKEY_AFTER: Duration = Duration::from_secs(120);
/// How long the previous epoch's key survives to admit reordered packets.
pub(crate) const KEY_GRACE: Duration = Duration::from_secs(3);
/// Refuse to send near counter exhaustion. Unreachable in practice.
const PN_LIMIT: u64 = 1 << 62;

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}
fn expand<const N: usize>(secret: &[u8; 32], label: &[u8], context: &[u8]) -> Zeroizing<[u8; N]> {
    let mut out = Zeroizing::new([0; N]);
    hkdf::Prk::new_less_safe(hkdf::HKDF_SHA256, secret)
        .expand(&[label, context], Len(N))
        .and_then(|okm| okm.fill(&mut out[..]))
        .expect("HKDF output length is a small constant");
    out
}

struct Epoch {
    number: u64,
    secret: Zeroizing<[u8; 32]>,
    key: LessSafeKey,
    iv: [u8; 12],
}
impl Epoch {
    fn new(number: u64, secret: Zeroizing<[u8; 32]>) -> Self {
        let key = expand::<32>(&secret, b"velark-native/1 key", &[]);
        let iv = expand::<12>(&secret, b"velark-native/1 iv", &[]);
        let key = UnboundKey::new(&AES_256_GCM, &key[..]).expect("key length matches");
        Self {
            number,
            secret,
            key: LessSafeKey::new(key),
            iv: *iv,
        }
    }
    /// Bind the traffic secret to the complete handshake transcript.
    fn first(split: &[u8; 32], transcript: &[u8]) -> Self {
        Self::new(0, expand(split, b"velark-native/1 traffic", transcript))
    }
    fn next(&self) -> Self {
        let secret = expand(&self.secret, b"velark-native/1 update", &[]);
        Self::new(self.number + 1, secret)
    }
    fn nonce(&self, pn: u64) -> Nonce {
        let mut n = self.iv;
        for (a, b) in n[4..].iter_mut().zip(pn.to_be_bytes()) {
            *a ^= b;
        }
        Nonce::assume_unique_for_key(n)
    }
}

pub(crate) struct Sealer {
    epoch: Epoch,
    next_pn: u64,
    since: Instant,
}
impl Sealer {
    pub fn new(split: &[u8; 32], transcript: &[u8], now: Instant) -> Self {
        Self {
            epoch: Epoch::first(split, transcript),
            next_pn: 0,
            since: now,
        }
    }
    pub fn next_pn(&self) -> u64 {
        self.next_pn
    }
    /// Leave a deliberate gap so acknowledgements of unsent packets are detectable.
    pub fn skip(&mut self) -> u64 {
        self.next_pn += 1;
        self.next_pn - 1
    }
    /// Protect `buf[HEADER..end]` in place. Returns the packet number and total length.
    #[inline(always)]
    pub fn seal(
        &mut self,
        now: Instant,
        cid: u32,
        buf: &mut [u8],
        end: usize,
    ) -> Option<(u64, usize)> {
        if now.saturating_duration_since(self.since) >= REKEY_AFTER {
            self.next_pn = self.next_pn.max((self.epoch.number + 1) << EPOCH_BITS);
        }
        let pn = self.next_pn;
        if pn >= PN_LIMIT {
            return None;
        }
        if pn >> EPOCH_BITS != self.epoch.number {
            self.epoch = self.epoch.next();
            self.since = now;
        }
        debug_assert_eq!(pn >> EPOCH_BITS, self.epoch.number);
        // Consumed before use: no failure below can make this number available again.
        self.next_pn += 1;
        let (head, rest) = buf.split_at_mut(HEADER);
        head[0] = PKT_DATA;
        head[1..5].copy_from_slice(&cid.to_be_bytes());
        head[5..9].copy_from_slice(&(pn as u32).to_be_bytes());
        let (plain, rest) = rest.split_at_mut(end - HEADER);
        let nonce = self.epoch.nonce(pn);
        let tag = self
            .epoch
            .key
            .seal_in_place_separate_tag(nonce, Aad::from(&*head), plain)
            .ok()?;
        rest[..TAG].copy_from_slice(tag.as_ref());
        Some((pn, end + TAG))
    }
}

pub(crate) struct Opener {
    current: Epoch,
    /// Derived on demand. Holding it cannot advance state until a packet authenticates.
    next: Option<Epoch>,
    previous: Option<(Epoch, Instant)>,
}
impl Opener {
    pub fn new(split: &[u8; 32], transcript: &[u8]) -> Self {
        Self {
            current: Epoch::first(split, transcript),
            next: None,
            previous: None,
        }
    }
    /// Authenticate and decrypt a data packet in place.
    #[inline(always)]
    pub fn open<'a>(&mut self, now: Instant, pn: u64, packet: &'a mut [u8]) -> Option<&'a [u8]> {
        let (head, body) = packet.split_at_mut_checked(HEADER)?;
        let number = pn >> EPOCH_BITS;
        let epoch = if number == self.current.number {
            &self.current
        } else if number == self.current.number + 1 {
            self.next.get_or_insert_with(|| self.current.next())
        } else {
            let (old, _) = self.previous.as_ref()?;
            (old.number == number).then_some(old)?
        };
        let nonce = epoch.nonce(pn);
        let plain = epoch
            .key
            .open_in_place(nonce, Aad::from(&*head), body)
            .ok()?;
        if number > self.current.number
            && let Some(next) = self.next.take()
        {
            let old = std::mem::replace(&mut self.current, next);
            self.previous = Some((old, now + KEY_GRACE));
        }
        Some(plain)
    }
    /// When the previous key must be erased.
    pub fn expiry(&self) -> Option<Instant> {
        self.previous.as_ref().map(|(_, at)| *at)
    }
    pub fn expire(&mut self, now: Instant) {
        if self.expiry().is_some_and(|at| at <= now) {
            self.previous = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(now: Instant) -> (Sealer, Opener) {
        (
            Sealer::new(&[7; 32], b"h", now),
            Opener::new(&[7; 32], b"h"),
        )
    }
    fn seal(s: &mut Sealer, now: Instant) -> (u64, Vec<u8>) {
        let mut buf = vec![0xaa; HEADER + 5 + TAG];
        let (pn, n) = s.seal(now, 1, &mut buf, HEADER + 5).unwrap();
        assert_eq!(n, buf.len());
        (pn, buf)
    }

    #[test]
    fn every_byte_is_authenticated() {
        let now = Instant::now();
        let (mut s, mut o) = pair(now);
        let (pn, good) = seal(&mut s, now);
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 1;
            assert!(o.open(now, pn, &mut bad).is_none(), "byte {i}");
        }
        for n in 0..good.len() {
            assert!(o.open(now, pn, &mut good.clone()[..n]).is_none());
        }
        assert!(o.open(now, pn + 1, &mut good.clone()).is_none());
        assert_eq!(o.open(now, pn, &mut good.clone()).unwrap(), [0xaa; 5]);
    }

    #[test]
    fn rekeys_by_count_and_time_and_erases_old_keys() {
        let now = Instant::now();
        let (mut s, mut o) = pair(now);
        let (old_pn, old) = seal(&mut s, now);
        s.next_pn = (1 << EPOCH_BITS) - 1;
        let (a, mut pa) = seal(&mut s, now);
        let (b, mut pb) = seal(&mut s, now);
        assert_eq!((a >> EPOCH_BITS, b >> EPOCH_BITS), (0, 1));
        // A forged packet for the next epoch must not advance the receiver.
        let mut forged = pb.clone();
        forged[HEADER] ^= 1;
        assert!(o.open(now, b, &mut forged).is_none());
        assert_eq!(o.current.number, 0);
        assert!(o.open(now, b, &mut pb).is_some());
        assert_eq!(o.current.number, 1);
        // Reordered packets from the old epoch stay readable, then the key is gone.
        assert!(o.open(now, a, &mut pa).is_some());
        o.expire(now + KEY_GRACE);
        assert!(o.open(now, old_pn, &mut old.clone()).is_none());
        let later = now + REKEY_AFTER;
        let (c, mut pc) = seal(&mut s, later);
        assert_eq!(c, 2 << EPOCH_BITS);
        assert!(o.open(later, c, &mut pc).is_some());
        assert_eq!(seal(&mut s, later).0, c + 1);
    }

    #[test]
    fn packet_numbers_never_repeat() {
        let now = Instant::now();
        let (mut s, _) = pair(now);
        let mut last = None;
        for i in 0..5000u32 {
            if i % 7 == 0 {
                s.skip();
            }
            let at = now + Duration::from_secs(i.into());
            let (pn, _) = seal(&mut s, at);
            assert!(last.is_none_or(|l| pn > l));
            last = Some(pn);
        }
        s.next_pn = PN_LIMIT;
        s.epoch.number = PN_LIMIT >> EPOCH_BITS;
        assert!(s.seal(now, 1, &mut [0; 64], 20).is_none());
    }
}
