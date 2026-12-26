//! With the processor's instructions for AES and for products without carries.
//!
//! Eight blocks at once, since such an instruction takes a few cycles but one or more can
//! start in every cycle. The sum over several blocks is reduced only once.
use super::{Rounds, lengths, prepare};
use crate::Zeroizing;
use op::V;

/// Blocks in one step of a long message.
const WIDE: usize = 8;
/// Blocks in one reduction at most: one of `aad`, what remains after the last step, and the
/// lengths.
const POWERS: usize = WIDE + 2;

#[repr(align(64))]
pub struct Key {
    rounds: Rounds,
    /// The factor of the sum to the powers 1, 2, 3 and so on.
    powers: Zeroizing<[u128; POWERS]>,
    /// Both halves of each added up.
    halves: Zeroizing<[u128; POWERS]>,
}

#[cfg(target_arch = "aarch64")]
pub fn available() -> bool {
    // This stands for the products as well.
    std::arch::is_aarch64_feature_detected!("aes")
        && std::arch::is_aarch64_feature_detected!("neon")
}
#[cfg(target_arch = "x86_64")]
pub fn available() -> bool {
    std::arch::is_x86_feature_detected!("aes")
        && std::arch::is_x86_feature_detected!("pclmulqdq")
        && std::arch::is_x86_feature_detected!("ssse3")
        && std::arch::is_x86_feature_detected!("sse4.1")
}

#[cfg(target_arch = "aarch64")]
mod op {
    use std::arch::aarch64::*;
    pub type V = uint8x16_t;

    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn load(from: &[u8; 16]) -> V {
        // SAFETY: 16 bytes may be read there, and alignment does not matter.
        unsafe { vld1q_u8(from.as_ptr()) }
    }
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn store(v: V, to: &mut [u8; 16]) {
        // SAFETY: 16 bytes may be written there, and alignment does not matter.
        unsafe { vst1q_u8(to.as_mut_ptr(), v) }
    }
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn xor(a: V, b: V) -> V {
        veorq_u8(a, b)
    }
    /// The bytes in the opposite order.
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn reverse(v: V) -> V {
        swap(vrev64q_u8(v))
    }
    /// The upper half below the lower.
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn swap(v: V) -> V {
        vextq_u8::<8>(v, v)
    }
    /// The lower half as the upper one, above zeros.
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn up(v: V) -> V {
        vextq_u8::<8>(vdupq_n_u8(0), v)
    }
    /// The upper half as the lower one, below zeros.
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn down(v: V) -> V {
        vextq_u8::<8>(v, vdupq_n_u8(0))
    }
    /// The product of the lower halves.
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn lower(a: V, b: V) -> V {
        let half = |v| vgetq_lane_p64::<0>(vreinterpretq_p64_u8(v));
        vreinterpretq_u8_p128(vmull_p64(half(a), half(b)))
    }
    /// The product of the upper halves.
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn upper(a: V, b: V) -> V {
        let (a, b) = (vreinterpretq_p64_u8(a), vreinterpretq_p64_u8(b));
        vreinterpretq_u8_p128(vmull_high_p64(a, b))
    }
    /// `base` with the number of a block in its last four bytes.
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn numbered(base: V, number: u32) -> V {
        let base = vreinterpretq_u32_u8(base);
        vreinterpretq_u8_u32(vsetq_lane_u32::<3>(number.to_be(), base))
    }
    #[target_feature(enable = "neon,aes")]
    #[inline]
    pub fn encrypt<const N: usize>(mut blocks: [V; N], keys: &[V; 15]) -> [V; N] {
        let mut i = 0;
        while i < 13 {
            let mut j = 0;
            while j < N {
                blocks[j] = vaesmcq_u8(vaeseq_u8(blocks[j], keys[i]));
                j += 1;
            }
            i += 1;
        }
        let mut j = 0;
        while j < N {
            blocks[j] = veorq_u8(vaeseq_u8(blocks[j], keys[13]), keys[14]);
            j += 1;
        }
        blocks
    }
}

#[cfg(target_arch = "x86_64")]
mod op {
    use std::arch::x86_64::*;
    pub type V = __m128i;

    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn load(from: &[u8; 16]) -> V {
        // SAFETY: 16 bytes may be read there, and alignment does not matter.
        unsafe { _mm_loadu_si128(from.as_ptr().cast()) }
    }
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn store(v: V, to: &mut [u8; 16]) {
        // SAFETY: 16 bytes may be written there, and alignment does not matter.
        unsafe { _mm_storeu_si128(to.as_mut_ptr().cast(), v) }
    }
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn xor(a: V, b: V) -> V {
        _mm_xor_si128(a, b)
    }
    /// The bytes in the opposite order.
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn reverse(v: V) -> V {
        let order = _mm_set_epi8(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
        _mm_shuffle_epi8(v, order)
    }
    /// The upper half below the lower.
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn swap(v: V) -> V {
        _mm_shuffle_epi32::<0x4e>(v)
    }
    /// The lower half as the upper one, above zeros.
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn up(v: V) -> V {
        _mm_slli_si128::<8>(v)
    }
    /// The upper half as the lower one, below zeros.
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn down(v: V) -> V {
        _mm_srli_si128::<8>(v)
    }
    /// The product of the lower halves.
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn lower(a: V, b: V) -> V {
        _mm_clmulepi64_si128::<0x00>(a, b)
    }
    /// The product of the upper halves.
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn upper(a: V, b: V) -> V {
        _mm_clmulepi64_si128::<0x11>(a, b)
    }
    /// `base` with the number of a block in its last four bytes.
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn numbered(base: V, number: u32) -> V {
        _mm_insert_epi32::<3>(base, number.to_be() as i32)
    }
    #[target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")]
    #[inline]
    pub fn encrypt<const N: usize>(mut blocks: [V; N], keys: &[V; 15]) -> [V; N] {
        let mut j = 0;
        while j < N {
            blocks[j] = _mm_xor_si128(blocks[j], keys[0]);
            j += 1;
        }
        let mut i = 1;
        while i < 14 {
            let mut j = 0;
            while j < N {
                blocks[j] = _mm_aesenc_si128(blocks[j], keys[i]);
                j += 1;
            }
            i += 1;
        }
        let mut j = 0;
        while j < N {
            blocks[j] = _mm_aesenclast_si128(blocks[j], keys[14]);
            j += 1;
        }
        blocks
    }
}

/// A sum of products that is not reduced yet.
#[derive(Clone, Copy)]
struct Sum {
    low: V,
    middle: V,
    high: V,
}
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
)]
#[inline]
fn vector(n: &u128) -> V {
    op::load(&n.to_le_bytes())
}
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
)]
#[inline]
fn number(v: V) -> u128 {
    let mut bytes = [0; 16];
    op::store(v, &mut bytes);
    u128::from_le_bytes(bytes)
}
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
)]
#[inline]
fn nothing() -> Sum {
    let zero = vector(&0);
    Sum {
        low: zero,
        middle: zero,
        high: zero,
    }
}
/// Add `a` times a factor, given with the sum of its halves.
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
)]
#[inline]
fn add(s: Sum, a: V, factor: V, halves: V) -> Sum {
    Sum {
        low: op::xor(s.low, op::lower(a, factor)),
        middle: op::xor(s.middle, op::lower(op::xor(a, op::swap(a)), halves)),
        high: op::xor(s.high, op::upper(a, factor)),
    }
}
/// Divide by x^128 modulo the polynomial, as RFC 8452 does.
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
)]
#[inline]
fn reduce(s: Sum) -> V {
    let middle = op::xor(s.middle, op::xor(s.low, s.high));
    let low = op::xor(s.low, op::up(middle));
    let high = op::xor(s.high, op::down(middle));
    // The upper half of the polynomial. Each step makes 64 bits of the lower half zero.
    let polynomial = vector(&0xc200_0000_0000_0000);
    let once = op::xor(op::swap(low), op::lower(low, polynomial));
    let twice = op::xor(op::swap(once), op::lower(once, polynomial));
    op::xor(high, twice)
}

impl Key {
    /// Requires what `available` checks.
    #[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
    #[cfg_attr(
        target_arch = "x86_64",
        target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
    )]
    pub fn new(rounds: Rounds) -> Self {
        let keys = rounds.each_ref().map(|r| vector(r));
        let [h] = op::encrypt([vector(&0)], &keys);
        let mut bytes = Zeroizing::new([0; 16]);
        op::store(h, &mut bytes);
        let factor = prepare(*bytes);
        let mut this = Self {
            rounds,
            powers: Zeroizing::new([factor; POWERS]),
            halves: Zeroizing::new([0; POWERS]),
        };
        for i in 0..POWERS {
            if i > 0 {
                let (a, b) = (vector(&this.powers[i - 1]), vector(&factor));
                let halves = op::xor(b, op::swap(b));
                this.powers[i] = number(reduce(add(nothing(), a, b, halves)));
            }
            this.halves[i] = this.powers[i] ^ this.powers[i].rotate_left(64);
        }
        this
    }
}

/// The running sum, while blocks are added that share one reduction.
struct Hash<'a> {
    key: &'a Key,
    /// Of all groups before.
    total: V,
    sum: Sum,
    /// Blocks still to come in this group.
    left: usize,
}
impl Hash<'_> {
    #[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
    #[cfg_attr(
        target_arch = "x86_64",
        target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
    )]
    #[inline]
    fn group(&mut self, blocks: usize) {
        self.left = blocks;
        self.sum = nothing();
    }
    /// Takes a block with its bytes reversed.
    #[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
    #[cfg_attr(
        target_arch = "x86_64",
        target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
    )]
    #[inline]
    fn add(&mut self, block: V) {
        let block = op::xor(block, self.total);
        self.total = vector(&0);
        self.left -= 1;
        let (power, halves) = (&self.key.powers[self.left], &self.key.halves[self.left]);
        self.sum = add(self.sum, block, vector(power), vector(halves));
        if self.left == 0 {
            self.total = reduce(self.sum);
        }
    }
}

/// Up to 16 bytes, followed by zeros.
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
)]
#[inline]
fn padded(part: &[u8]) -> V {
    let mut block = [0; 16];
    block[..part.len()].copy_from_slice(part);
    op::load(&block)
}

/// Requires what `available` checks.
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "aes,pclmulqdq,ssse3,sse4.1")
)]
pub fn crypt<const SEAL: bool>(
    key: &Key,
    nonce: &[u8; 12],
    aad: &[u8],
    data: &mut [u8],
) -> [u8; 16] {
    let sizes = lengths(aad.len(), data.len());
    let keys = key.rounds.each_ref().map(|r| vector(r));
    let base = padded(nonce);
    // Block 1 masks the tag, those from 2 on the content.
    let mut next = 2u32;
    let mut hash = Hash {
        key,
        total: vector(&0),
        sum: nothing(),
        left: 0,
    };
    let (wide, rest) = data.as_chunks_mut::<{ 16 * WIDE }>();
    let last = rest.len().div_ceil(16) + 1;
    // A short header of a short message shares the reduction of its content.
    let shared = wide.is_empty() && aad.len() <= 16;
    if shared {
        hash.group(aad.len().div_ceil(16) + last);
        if !aad.is_empty() {
            hash.add(op::reverse(padded(aad)));
        }
    } else {
        for part in aad.chunks(16 * WIDE) {
            hash.group(part.len().div_ceil(16));
            for block in part.chunks(16) {
                hash.add(op::reverse(padded(block)));
            }
        }
    }

    let powers: [V; WIDE] = std::array::from_fn(|i| vector(&key.powers[WIDE - 1 - i]));
    let halves: [V; WIDE] = std::array::from_fn(|i| vector(&key.halves[WIDE - 1 - i]));
    for part in wide {
        let numbers = std::array::from_fn(|i| op::numbered(base, next.wrapping_add(i as u32)));
        next = next.wrapping_add(WIDE as u32);
        let stream = op::encrypt::<WIDE>(numbers, &keys);
        let blocks = part.as_chunks_mut::<16>().0;
        let mut sum = nothing();
        let mut i = 0;
        while i < WIDE {
            let given = op::load(&blocks[i]);
            let made = op::xor(given, stream[i]);
            op::store(made, &mut blocks[i]);
            let mut sealed = op::reverse(if SEAL { made } else { given });
            if i == 0 {
                sealed = op::xor(sealed, hash.total);
            }
            sum = add(sum, sealed, powers[i], halves[i]);
            i += 1;
        }
        hash.total = reduce(sum);
    }

    if !shared {
        hash.group(last);
    }
    // The block for the tag comes first. Four take hardly longer than one.
    let mut stream = [vector(&0); WIDE + 4];
    for (group, four) in stream.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        if 4 * group >= last {
            break;
        }
        let numbers = std::array::from_fn(|i| {
            let number = match 4 * group + i {
                0 => 1,
                i => next.wrapping_add(i as u32 - 1),
            };
            op::numbered(base, number)
        });
        *four = op::encrypt::<4>(numbers, &keys);
    }
    let (blocks, end) = rest.as_chunks_mut::<16>();
    let after = 1 + blocks.len();
    for (block, stream) in blocks.iter_mut().zip(&stream[1..]) {
        let given = op::load(block);
        let made = op::xor(given, *stream);
        op::store(made, block);
        hash.add(op::reverse(if SEAL { made } else { given }));
    }
    if !end.is_empty() {
        let given = padded(end);
        let mut made = [0; 16];
        op::store(op::xor(given, stream[after]), &mut made);
        end.copy_from_slice(&made[..end.len()]);
        hash.add(op::reverse(if SEAL { padded(end) } else { given }));
    }
    hash.add(vector(&sizes));
    let mut tag = [0; 16];
    op::store(op::xor(op::reverse(hash.total), stream[0]), &mut tag);
    tag
}
