//! Packet and frame layout. Every decoder is total: hostile input yields `None`.

/// Datagrams start at this size, which every IPv6 path carries. Handshakes keep it.
pub(crate) const BASE_DATAGRAM: usize = 1200;
/// Largest UDP payload ever sent or accepted, for paths with jumbo frames.
pub const MAX_DATAGRAM: usize = 8952;
/// Application bytes in one fragment of an unreliable message, and in a reliable
/// segment while datagrams have their first size. Larger messages are split.
pub const MAX_FRAGMENT: usize = 1120;
/// Longest reliable segment. It fills a datagram on an ordinary Ethernet path.
pub(crate) const MAX_SEGMENT: usize = 1400;

pub(crate) const HEADER: usize = 9;
pub(crate) const TAG: usize = 16;
/// End of the plaintext area of a datagram that any path carries.
pub(crate) const PLAIN_END: usize = BASE_DATAGRAM - TAG;

pub(crate) const PKT_INIT: u8 = 1;
pub(crate) const PKT_COOKIE: u8 = 2;
pub(crate) const PKT_RESPONSE: u8 = 3;
pub(crate) const PKT_DATA: u8 = 0x40;

pub(crate) const F_PING: u8 = 1;
pub(crate) const F_CLOSE: u8 = 2;
pub(crate) const F_ACK: u8 = 3;
/// Prove that the peer receives at a new address. Both carry the same token.
pub(crate) const F_PATH_CHALLENGE: u8 = 4;
pub(crate) const F_PATH_RESPONSE: u8 = 5;
pub(crate) type PathToken = [u8; 8];
/// Data frame types are `mode << 4 | flags`.
pub(crate) const HAS_LEN: u8 = 1;
/// Unreliable: a fragment header follows. Reliable: more segments of this message follow.
pub(crate) const FRAG: u8 = 2;
/// Unreliable: a parity header follows and the payload is redundancy.
/// Reliable: a header follows and the payload is one half of a segment.
pub(crate) const PARITY: u8 = 4;

const HALF_MORE: u8 = PARITY | FRAG;

pub(crate) const ACK_WORDS: usize = 4;
pub(crate) const MIN_ACK: usize = 18;
pub(crate) const MAX_ACK: usize = 10 + 8 * ACK_WORDS;
/// Largest data frame header: type, channel, sequence, row, count, last length, length.
pub(crate) const MAX_DATA_HEADER: usize = 13;

const _: () = assert!(HEADER + MAX_ACK + MAX_DATA_HEADER + MAX_FRAGMENT <= PLAIN_END);

/// Recover a full counter from its low 32 bits, choosing the value closest to `near`.
pub(crate) fn expand(low: u32, near: u64) -> Option<u64> {
    let diff = low.wrapping_sub(near as u32) as i32;
    near.checked_add_signed(diff.into())
}

pub(crate) struct Reader<'a>(pub &'a [u8]);
impl<'a> Reader<'a> {
    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }
    pub fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }
    pub fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_be_bytes)
    }
}

/// Appends to a caller-sized datagram buffer. Callers check `room` first.
pub(crate) struct Writer<'a> {
    pub buf: &'a mut [u8],
    pub at: usize,
    /// Where the plaintext must end.
    pub end: usize,
}
impl Writer<'_> {
    pub fn room(&self) -> usize {
        self.end.saturating_sub(self.at)
    }
    pub fn put(&mut self, b: &[u8]) {
        self.buf[self.at..self.at + b.len()].copy_from_slice(b);
        self.at += b.len();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shard {
    /// Fragment `index` of `count`.
    Data { index: u16, count: u16 },
    /// Parity over all `count` fragments, the last of which has `last_len` bytes.
    Parity { row: u8, count: u16, last_len: u16 },
    /// One half of a reliable segment of `total` bytes that is too long for the path.
    Half { second: bool, total: u16 },
}
impl Shard {
    pub fn count(self) -> u16 {
        match self {
            Self::Data { count, .. } | Self::Parity { count, .. } => count,
            Self::Half { .. } => 2,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Data<'a> {
    pub mode: u8,
    pub channel: u8,
    pub seq: u32,
    /// Which part of a fragmented unreliable message this is.
    pub shard: Option<Shard>,
    /// Reliable message continues in the next segment.
    pub more: bool,
    pub payload: &'a [u8],
}
impl Data<'_> {
    pub fn header_len(&self, with_len: bool) -> usize {
        let shard = match self.shard {
            None => 0,
            Some(Shard::Data { .. }) => 4,
            Some(Shard::Parity { .. }) => 5,
            Some(Shard::Half { .. }) => 3,
        };
        6 + shard + if with_len { 2 } else { 0 }
    }
    /// Write an unfragmented message as the last frame of its packet, where the
    /// length is implied.
    #[inline]
    pub fn write_last(&self, w: &mut Writer<'_>) {
        let s = self.seq.to_be_bytes();
        w.put(&[self.mode << 4, self.channel, s[0], s[1], s[2], s[3]]);
        w.put(self.payload);
    }
    pub fn write(&self, w: &mut Writer<'_>, with_len: bool) {
        let flag = match self.shard {
            Some(Shard::Data { .. }) => FRAG,
            Some(Shard::Parity { .. }) => PARITY,
            Some(Shard::Half { .. }) if self.more => PARITY | FRAG,
            Some(Shard::Half { .. }) => PARITY,
            None if self.more => FRAG,
            None => 0,
        };
        let s = self.seq.to_be_bytes();
        let kind = self.mode << 4 | flag | u8::from(with_len);
        w.put(&[kind, self.channel, s[0], s[1], s[2], s[3]]);
        match self.shard {
            None => {}
            Some(Shard::Data { index, count }) => {
                w.put(&index.to_be_bytes());
                w.put(&count.to_be_bytes());
            }
            Some(Shard::Parity {
                row,
                count,
                last_len,
            }) => {
                w.put(&[row]);
                w.put(&count.to_be_bytes());
                w.put(&last_len.to_be_bytes());
            }
            Some(Shard::Half { second, total }) => {
                w.put(&[u8::from(second)]);
                w.put(&total.to_be_bytes());
            }
        }
        if with_len {
            w.put(&(self.payload.len() as u16).to_be_bytes());
        }
        w.put(self.payload);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ack {
    pub largest: u32,
    pub delay_us: u32,
    pub words: [u64; ACK_WORDS],
    pub len: usize,
}
impl Ack {
    /// Whether it reports our packet `pn`, which must have been sent.
    pub fn covers(&self, pn: u64) -> bool {
        let back = self.largest.wrapping_sub(pn as u32) as usize;
        back < 64 * ACK_WORDS && self.words[back / 64] >> (back % 64) & 1 == 1
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Frame<'a> {
    Ping,
    Close(u16),
    Ack(Ack),
    PathChallenge(PathToken),
    PathResponse(PathToken),
    Data(Data<'a>),
}

#[inline(always)]
pub(crate) fn read_frame<'a>(r: &mut Reader<'a>) -> Option<Frame<'a>> {
    let kind = r.u8()?;
    Some(match kind {
        F_PING => Frame::Ping,
        F_CLOSE => Frame::Close(r.u16()?),
        F_PATH_CHALLENGE => Frame::PathChallenge(r.array()?),
        F_PATH_RESPONSE => Frame::PathResponse(r.array()?),
        F_ACK => {
            let [a, b, c, d, e, f, g, h, len] = r.array()?;
            let len = len as usize;
            let mut words = [0; ACK_WORDS];
            if len == 0 || len > ACK_WORDS {
                return None;
            }
            words[0] = r.u64()?;
            for w in &mut words[1..len] {
                *w = r.u64()?;
            }
            Frame::Ack(Ack {
                largest: u32::from_be_bytes([a, b, c, d]),
                delay_us: u32::from_be_bytes([e, f, g, h]),
                words,
                len,
            })
        }
        0x10..=0x3f if kind & 0x08 == 0 => {
            let mode = kind >> 4;
            let [channel, a, b, c, d] = r.array()?;
            let seq = u32::from_be_bytes([a, b, c, d]);
            let shard = match kind & (FRAG | PARITY) {
                FRAG if mode != 3 => Some(Shard::Data {
                    index: r.u16()?,
                    count: r.u16()?,
                }),
                PARITY if mode != 3 => Some(Shard::Parity {
                    row: r.u8()?,
                    count: r.u16()?,
                    last_len: r.u16()?,
                }),
                PARITY | HALF_MORE if mode == 3 => Some(Shard::Half {
                    second: match r.u8()? {
                        0 => false,
                        1 => true,
                        _ => return None,
                    },
                    total: r.u16()?,
                }),
                0 | FRAG => None,
                _ => return None,
            };
            let n = if kind & HAS_LEN != 0 {
                r.u16()? as usize
            } else {
                r.0.len()
            };
            if n > if mode == 3 { MAX_SEGMENT } else { MAX_FRAGMENT } {
                return None;
            }
            Frame::Data(Data {
                mode,
                channel,
                seq,
                shard,
                more: kind & FRAG != 0 && mode == 3,
                payload: r.bytes(n)?,
            })
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_across_wraps() {
        assert_eq!(expand(5, 0), Some(5));
        assert_eq!(expand(u32::MAX, 0), None);
        assert_eq!(expand(2, u64::from(u32::MAX)), Some((1 << 32) + 2));
        assert_eq!(expand(u32::MAX, 1 << 32), Some(u64::from(u32::MAX)));
        assert_eq!(expand(0, u64::MAX), None);
    }

    #[test]
    fn data_round_trips_in_every_shape() {
        for (mode, shard, more) in [
            (1, None, false),
            (2, Some(Shard::Data { index: 1, count: 3 }), false),
            (
                1,
                Some(Shard::Parity {
                    row: 1,
                    count: 3,
                    last_len: 5,
                }),
                false,
            ),
            (3, None, true),
            (
                3,
                Some(Shard::Half {
                    second: true,
                    total: 1300,
                }),
                true,
            ),
            (
                3,
                Some(Shard::Half {
                    second: false,
                    total: 1300,
                }),
                false,
            ),
            (3, None, false),
        ] {
            for with_len in [false, true] {
                let d = Data {
                    mode,
                    channel: 9,
                    seq: 0x0102_0304,
                    shard,
                    more,
                    payload: b"hello",
                };
                let mut buf = [0; MAX_DATAGRAM];
                let mut w = Writer {
                    buf: &mut buf,
                    at: 0,
                    end: MAX_DATAGRAM,
                };
                d.write(&mut w, with_len);
                let n = w.at;
                assert_eq!(n, d.header_len(with_len) + 5);
                let mut r = Reader(&buf[..n]);
                assert_eq!(read_frame(&mut r), Some(Frame::Data(d)));
                assert!(r.0.is_empty());
            }
        }
    }

    #[test]
    fn rejects_malformed_frames() {
        for bad in [
            &[][..],
            &[0],
            &[2, 0],
            &[4, 0, 0, 0, 0, 0, 0, 0],
            &[5],
            &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &[3, 0, 0, 0, 0, 0, 0, 0, 0, 5],
            &[0x18, 0, 0, 0, 0, 0],
            &[0x16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &[0x14, 0, 0, 0, 0, 0, 0, 0, 2, 0],
            &[0x34, 0, 0, 0, 0, 0, 2, 5, 0, 1],
            &[0x34, 0, 0, 0, 0, 0, 1, 5],
            &[0x11, 0, 0, 0, 0, 0, 0, 9, 1],
            &[0x12, 0, 0, 0, 0, 0, 0],
            &[0x40, 0, 0, 0, 0, 0],
        ] {
            assert_eq!(read_frame(&mut Reader(bad)), None, "{bad:?}");
        }
        let mut big = vec![0x10; 6];
        big.resize(6 + MAX_FRAGMENT + 1, 0);
        assert_eq!(read_frame(&mut Reader(&big)), None);
    }
}
