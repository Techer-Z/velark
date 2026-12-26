//! For processors without instructions for AES. Four blocks at once, with bit `i` of all
//! their bytes in word `i`, so that a table becomes a few dozen logical operations.
use super::{Rounds, lengths, prepare};
use crate::Zeroizing;

/// Bit `4 * column + row` of every 16 belongs to that byte of a block.
type Planes = [u64; 8];

pub struct Key {
    rounds: Zeroizing<[Planes; 15]>,
    hash: Zeroizing<[u128; 1]>,
}
impl Key {
    pub fn new(rounds: &Rounds) -> Self {
        let mut sliced = Zeroizing::new([[0; 8]; 15]);
        for (s, r) in sliced.iter_mut().zip(rounds.iter()) {
            *s = slice(&[r.to_le_bytes(); 4]);
        }
        let mut this = Self {
            rounds: sliced,
            hash: Zeroizing::new([0]),
        };
        this.hash[0] = prepare(this.encrypt(&[[0; 16]; 4])[0]);
        this
    }
    fn encrypt(&self, blocks: &[[u8; 16]; 4]) -> [[u8; 16]; 4] {
        let mut s = slice(blocks);
        add(&mut s, &self.rounds[0]);
        for key in &self.rounds[1..14] {
            substitute_all(&mut s);
            shift_rows(&mut s);
            mix_columns(&mut s);
            add(&mut s, key);
        }
        substitute_all(&mut s);
        shift_rows(&mut s);
        add(&mut s, &self.rounds[14]);
        unslice(&s)
    }
}

pub fn crypt<const SEAL: bool>(
    key: &Key,
    nonce: &[u8; 12],
    aad: &[u8],
    data: &mut [u8],
) -> [u8; 16] {
    let h = key.hash[0];
    let mut sum = 0;
    let mut absorb = |data: &[u8]| {
        for part in data.chunks(16) {
            let mut block = [0; 16];
            block[..part.len()].copy_from_slice(part);
            sum = multiply(sum ^ u128::from_be_bytes(block), h);
        }
    };
    absorb(aad);
    let sizes = lengths(aad.len(), data.len());
    let mut mask = [0; 16];
    // Block 1 masks the tag, those from 2 on the content.
    let mut next = 1u32;
    let mut stream = |from: usize| {
        let mut blocks = [[0; 16]; 4];
        for b in blocks.iter_mut().skip(from) {
            b[..12].copy_from_slice(nonce);
            b[12..].copy_from_slice(&next.to_be_bytes());
            next = next.wrapping_add(1);
        }
        key.encrypt(&blocks)
    };
    // The first time, the block for the tag takes the place of one.
    let head = data.len().min(48);
    let (first, others) = data.split_at_mut(head);
    let blocks = stream(0);
    mask.copy_from_slice(&blocks[0]);
    let mut apply = |part: &mut [u8], stream: &[u8]| {
        if !SEAL {
            absorb(part);
        }
        part.iter_mut().zip(stream).for_each(|(d, s)| *d ^= s);
        if SEAL {
            absorb(part);
        }
    };
    apply(first, blocks[1..].as_flattened());
    for part in others.chunks_mut(64) {
        apply(part, stream(0).as_flattened());
    }
    let tag = multiply(sum ^ sizes, h) ^ u128::from_be_bytes(mask);
    tag.to_be_bytes()
}

// ---- the sum of GCM ----

/// `a * b / x^128`, as RFC 8452 defines it.
fn multiply(a: u128, b: u128) -> u128 {
    let (a0, a1, b0, b1) = (a as u64, (a >> 64) as u64, b as u64, (b >> 64) as u64);
    let (low, high) = (carryless(a0, b0), carryless(a1, b1));
    let middle = carryless(a0 ^ a1, b0 ^ b1) ^ low ^ high;
    let low = low ^ middle << 64;
    let high = high ^ middle >> 64;
    // Adds multiples of the polynomial that make the lower half zero.
    let fold = |v: u128| {
        let w = u128::from(v as u64);
        v.rotate_left(64) ^ w << 63 ^ w << 62 ^ w << 57
    };
    high ^ fold(fold(low))
}
fn carryless(a: u64, b: u64) -> u128 {
    let high = lower_half(a.reverse_bits(), b.reverse_bits()).reverse_bits() >> 1;
    u128::from(high) << 64 | u128::from(lower_half(a, b))
}
/// The lower half of a product without carries. Every fourth bit leaves room for the carries of
/// an ordinary multiplication, which are then dropped.
fn lower_half(a: u64, b: u64) -> u64 {
    const EVERY: u64 = 0x1111_1111_1111_1111;
    let split = |x: u64| [0, 1, 2, 3].map(|i| x & EVERY << i);
    let (a, b) = (split(a), split(b));
    let mut out = 0;
    for i in 0..4 {
        let sum = (0..4).fold(0, |s, j| s ^ a[j].wrapping_mul(b[(4 + i - j) % 4]));
        out |= sum & EVERY << i;
    }
    out
}
// ---- AES ----

/// Turn a square of 8 by 8 bits over.
fn transpose(mut x: u64) -> u64 {
    for (shift, mask) in [
        (7, 0x00aa_00aa_00aa_00aa),
        (14, 0x0000_cccc_0000_cccc),
        (28, 0x0000_0000_f0f0_f0f0),
    ] {
        let t = (x ^ x >> shift) & mask;
        x ^= t ^ t << shift;
    }
    x
}
fn slice(blocks: &[[u8; 16]; 4]) -> Planes {
    let mut planes = [0; 8];
    for (j, bytes) in blocks.as_flattened().as_chunks::<8>().0.iter().enumerate() {
        let bits = transpose(u64::from_le_bytes(*bytes));
        for (i, p) in planes.iter_mut().enumerate() {
            *p |= (bits >> (8 * i) & 0xff) << (8 * j);
        }
    }
    planes
}
fn unslice(planes: &Planes) -> [[u8; 16]; 4] {
    let mut blocks = [[0; 16]; 4];
    let bytes = blocks.as_flattened_mut().as_chunks_mut::<8>().0;
    for (j, bytes) in bytes.iter_mut().enumerate() {
        let bits = planes.iter().enumerate();
        let bits = bits.fold(0, |w, (i, p)| w | (p >> (8 * j) & 0xff) << (8 * i));
        *bytes = transpose(bits).to_le_bytes();
    }
    blocks
}
fn add(s: &mut Planes, key: &Planes) {
    s.iter_mut().zip(key).for_each(|(s, k)| *s ^= k);
}
/// Row `r` of a block turns left by `r` columns.
fn shift_rows(s: &mut Planes) {
    for p in s {
        let row = |r: u32| *p & 0x1111_1111_1111_1111 << r;
        let turn = |x: u64, by: u32| {
            let stay = u64::MAX / 0xffff * (0xffff >> by);
            x >> by & stay | x << (16 - by) & !stay
        };
        *p = row(0) | turn(row(1), 4) | turn(row(2), 8) | turn(row(3), 12);
    }
}
fn mix_columns(s: &mut Planes) {
    let next = |x: u64| x >> 1 & 0x7777_7777_7777_7777 | x << 3 & 0x8888_8888_8888_8888;
    let after = |x: u64| x >> 2 & 0x3333_3333_3333_3333 | x << 2 & 0xcccc_cccc_cccc_cccc;
    let one = s.map(next);
    let pair: Planes = std::array::from_fn(|i| s[i] ^ one[i]);
    for i in 0..8 {
        // Twice the pair: one bit up, and what falls out comes back in four places.
        let carry = if matches!(i, 0 | 1 | 3 | 4) {
            pair[7]
        } else {
            0
        };
        let double = carry ^ if i > 0 { pair[i - 1] } else { 0 };
        s[i] = double ^ one[i] ^ after(pair[i]);
    }
}
/// The table of AES for the four bytes of a word.
pub fn substitute(word: u32) -> u32 {
    let mut blocks = [[0; 16]; 4];
    blocks[0][..4].copy_from_slice(&word.to_le_bytes());
    let mut s = slice(&blocks);
    substitute_all(&mut s);
    let [[a, b, c, d, ..], ..] = unslice(&s);
    u32::from_le_bytes([a, b, c, d])
}
/// The table of AES as the circuit of Boyar and Peralta, "A small depth-16 circuit for the
/// AES S-box", 2011. The names are theirs.
#[rustfmt::skip]
fn substitute_all(q: &mut Planes) {
    let [x7, x6, x5, x4, x3, x2, x1, x0] = *q;
    let (y14, y13, y9, y8, t0) = (x3 ^ x5, x0 ^ x6, x0 ^ x3, x0 ^ x5, x1 ^ x2);
    let y1 = t0 ^ x7; let y4 = y1 ^ x3; let y12 = y13 ^ y14; let y2 = y1 ^ x0;
    let y5 = y1 ^ x6; let y3 = y5 ^ y8; let t1 = x4 ^ y12; let y15 = t1 ^ x5;
    let y20 = t1 ^ x1; let y6 = y15 ^ x7; let y10 = y15 ^ t0; let y11 = y20 ^ y9;
    let y7 = x7 ^ y11; let y17 = y10 ^ y11; let y19 = y10 ^ y8; let y16 = t0 ^ y11;
    let y21 = y13 ^ y16; let y18 = x0 ^ y16;

    let t2 = y12 & y15; let t3 = y3 & y6; let t4 = t3 ^ t2; let t5 = y4 & x7;
    let t6 = t5 ^ t2; let t7 = y13 & y16; let t8 = y5 & y1; let t9 = t8 ^ t7;
    let t10 = y2 & y7; let t11 = t10 ^ t7; let t12 = y9 & y11; let t13 = y14 & y17;
    let t14 = t13 ^ t12; let t15 = y8 & y10; let t16 = t15 ^ t12; let t17 = t4 ^ t14;
    let t18 = t6 ^ t16; let t19 = t9 ^ t14; let t20 = t11 ^ t16; let t21 = t17 ^ y20;
    let t22 = t18 ^ y19; let t23 = t19 ^ y21; let t24 = t20 ^ y18;

    let t25 = t21 ^ t22; let t26 = t21 & t23; let t27 = t24 ^ t26; let t28 = t25 & t27;
    let t29 = t28 ^ t22; let t30 = t23 ^ t24; let t31 = t22 ^ t26; let t32 = t31 & t30;
    let t33 = t32 ^ t24; let t34 = t23 ^ t33; let t35 = t27 ^ t33; let t36 = t24 & t35;
    let t37 = t36 ^ t34; let t38 = t27 ^ t36; let t39 = t29 & t38; let t40 = t25 ^ t39;
    let t41 = t40 ^ t37; let t42 = t29 ^ t33; let t43 = t29 ^ t40; let t44 = t33 ^ t37;
    let t45 = t42 ^ t41;

    let z0 = t44 & y15; let z1 = t37 & y6; let z2 = t33 & x7; let z3 = t43 & y16;
    let z4 = t40 & y1; let z5 = t29 & y7; let z6 = t42 & y11; let z7 = t45 & y17;
    let z8 = t41 & y10; let z9 = t44 & y12; let z10 = t37 & y3; let z11 = t33 & y4;
    let z12 = t43 & y13; let z13 = t40 & y5; let z14 = t29 & y2; let z15 = t42 & y9;
    let z16 = t45 & y14; let z17 = t41 & y8;

    let t46 = z15 ^ z16; let t47 = z10 ^ z11; let t48 = z5 ^ z13; let t49 = z9 ^ z10;
    let t50 = z2 ^ z12; let t51 = z2 ^ z5; let t52 = z7 ^ z8; let t53 = z0 ^ z3;
    let t54 = z6 ^ z7; let t55 = z16 ^ z17; let t56 = z12 ^ t48; let t57 = t50 ^ t53;
    let t58 = z4 ^ t46; let t59 = z3 ^ t54; let t60 = t46 ^ t57; let t61 = z14 ^ t57;
    let t62 = t52 ^ t58; let t63 = t49 ^ t58; let t64 = z4 ^ t59; let t65 = t61 ^ t62;
    let t66 = z1 ^ t63;
    let s0 = t59 ^ t63; let s6 = t56 ^ !t62; let s7 = t48 ^ !t60; let t67 = t64 ^ t65;
    let s3 = t53 ^ t66; let s4 = t51 ^ t66; let s5 = t47 ^ t65; let s1 = t64 ^ !s3;
    let s2 = t55 ^ !t67;
    *q = [s7, s6, s5, s4, s3, s2, s1, s0];
}
