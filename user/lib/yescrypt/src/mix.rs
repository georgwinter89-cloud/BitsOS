//! The memory-hard core of yescrypt-ref.c (yescrypt 1.1, as libxcrypt 4.5.2 builds it): Salsa20, BlockMix with
//! Salsa20/8 and with pwxform, SMix1 and SMix2. Blocks are kept "SIMD shuffled" as the reference keeps them, so
//! Integerify reads words 0 and 13.

/// pwxform's fixed shape: libxcrypt accepts only this flavour (ROUNDS_6 | GATHER_4 | SIMPLE_2 | SBOX_12K).
const PWX_SIMPLE: usize = 2;
const PWX_GATHER: usize = 4;
const PWX_ROUNDS: usize = 6;
const S_WIDTH: usize = 8;
const PWX_WORDS: usize = PWX_GATHER * PWX_SIMPLE * 2;
/// One S-box in 64-bit lanes (two words each).
const S_LANES: usize = (1 << S_WIDTH) * PWX_SIMPLE;
/// The three S-boxes in words (Sbytes / 4).
pub const S_WORDS: usize = 3 * S_LANES * 2;
const S_MASK: u32 = (((1 << S_WIDTH) - 1) * PWX_SIMPLE * 8) as u32;

fn salsa20(b: &mut [u32], rounds: usize) {
    let mut x = [0u32; 16];
    for i in 0..16 {
        x[i * 5 % 16] = b[i];
    }
    let r = |a: u32, n: u32| a.rotate_left(n);
    for _ in 0..rounds / 2 {
        x[4] ^= r(x[0].wrapping_add(x[12]), 7);
        x[8] ^= r(x[4].wrapping_add(x[0]), 9);
        x[12] ^= r(x[8].wrapping_add(x[4]), 13);
        x[0] ^= r(x[12].wrapping_add(x[8]), 18);
        x[9] ^= r(x[5].wrapping_add(x[1]), 7);
        x[13] ^= r(x[9].wrapping_add(x[5]), 9);
        x[1] ^= r(x[13].wrapping_add(x[9]), 13);
        x[5] ^= r(x[1].wrapping_add(x[13]), 18);
        x[14] ^= r(x[10].wrapping_add(x[6]), 7);
        x[2] ^= r(x[14].wrapping_add(x[10]), 9);
        x[6] ^= r(x[2].wrapping_add(x[14]), 13);
        x[10] ^= r(x[6].wrapping_add(x[2]), 18);
        x[3] ^= r(x[15].wrapping_add(x[11]), 7);
        x[7] ^= r(x[3].wrapping_add(x[15]), 9);
        x[11] ^= r(x[7].wrapping_add(x[3]), 13);
        x[15] ^= r(x[11].wrapping_add(x[7]), 18);
        x[1] ^= r(x[0].wrapping_add(x[3]), 7);
        x[2] ^= r(x[1].wrapping_add(x[0]), 9);
        x[3] ^= r(x[2].wrapping_add(x[1]), 13);
        x[0] ^= r(x[3].wrapping_add(x[2]), 18);
        x[6] ^= r(x[5].wrapping_add(x[4]), 7);
        x[7] ^= r(x[6].wrapping_add(x[5]), 9);
        x[4] ^= r(x[7].wrapping_add(x[6]), 13);
        x[5] ^= r(x[4].wrapping_add(x[7]), 18);
        x[11] ^= r(x[10].wrapping_add(x[9]), 7);
        x[8] ^= r(x[11].wrapping_add(x[10]), 9);
        x[9] ^= r(x[8].wrapping_add(x[11]), 13);
        x[10] ^= r(x[9].wrapping_add(x[8]), 18);
        x[12] ^= r(x[15].wrapping_add(x[14]), 7);
        x[13] ^= r(x[12].wrapping_add(x[15]), 9);
        x[14] ^= r(x[13].wrapping_add(x[12]), 13);
        x[15] ^= r(x[14].wrapping_add(x[13]), 18);
    }
    for i in 0..16 {
        b[i] = b[i].wrapping_add(x[i * 5 % 16]);
    }
}

fn xor(dst: &mut [u32], src: &[u32]) {
    for (d, s) in dst.iter_mut().zip(src) {
        *d ^= *s;
    }
}

fn blockmix_salsa8(b: &mut [u32], y: &mut [u32], r: usize) {
    let mut x = [0u32; 16];
    x.copy_from_slice(&b[(2 * r - 1) * 16..2 * r * 16]);
    for i in 0..2 * r {
        xor(&mut x, &b[i * 16..i * 16 + 16]);
        salsa20(&mut x, 8);
        y[i * 16..i * 16 + 16].copy_from_slice(&x);
    }
    for i in 0..r {
        b[i * 16..i * 16 + 16].copy_from_slice(&y[i * 32..i * 32 + 16]);
        b[(i + r) * 16..(i + r) * 16 + 16].copy_from_slice(&y[i * 32 + 16..i * 32 + 32]);
    }
}

/// The S-boxes of one thread: S0, S1, S2 as offsets (in 64-bit lanes) into `s`, and the write position `w`.
pub struct Pwx {
    pub s: Vec<u32>,
    s0: usize,
    s1: usize,
    s2: usize,
    w: usize,
}

impl Pwx {
    pub fn new() -> Pwx {
        Pwx { s: vec![0; S_WORDS], s0: 0, s1: 0, s2: 0, w: 0 }
    }

    /// Steps 19-22 of smix: S2, S1, S0 in that order, writing from the start.
    pub fn arm(&mut self) {
        self.s2 = 0;
        self.s1 = S_LANES;
        self.s0 = 2 * S_LANES;
        self.w = 0;
    }

    fn lane(&self, at: usize) -> u64 {
        ((self.s[2 * at + 1] as u64) << 32) | self.s[2 * at] as u64
    }

    fn pwxform(&mut self, b: &mut [u32; PWX_WORDS]) {
        let mut w = self.w;
        for i in 0..PWX_ROUNDS {
            for j in 0..PWX_GATHER {
                let base = j * PWX_SIMPLE * 2;
                let p0 = self.s0 + ((b[base] & S_MASK) / 8) as usize;
                let p1 = self.s1 + ((b[base + 1] & S_MASK) / 8) as usize;
                for k in 0..PWX_SIMPLE {
                    let (lo, hi) = (b[base + 2 * k], b[base + 2 * k + 1]);
                    let x = ((hi as u64) * (lo as u64)).wrapping_add(self.lane(p0 + k)) ^ self.lane(p1 + k);
                    b[base + 2 * k] = x as u32;
                    b[base + 2 * k + 1] = (x >> 32) as u32;
                }
                if i != 0 && i != PWX_ROUNDS - 1 {
                    for k in 0..PWX_SIMPLE {
                        let at = 2 * (self.s2 + w + k);
                        self.s[at] = b[base + 2 * k];
                        self.s[at + 1] = b[base + 2 * k + 1];
                    }
                    w += PWX_SIMPLE;
                }
            }
        }
        (self.s0, self.s1, self.s2) = (self.s2, self.s0, self.s1);
        self.w = w & (S_LANES - 1);
    }

    fn blockmix(&mut self, b: &mut [u32], r: usize) {
        let r1 = 128 * r / (PWX_WORDS * 4);
        let mut x = [0u32; PWX_WORDS];
        x.copy_from_slice(&b[(r1 - 1) * PWX_WORDS..r1 * PWX_WORDS]);
        for i in 0..r1 {
            let blk = &mut b[i * PWX_WORDS..(i + 1) * PWX_WORDS];
            if r1 > 1 {
                xor(&mut x, blk);
            }
            self.pwxform(&mut x);
            blk.copy_from_slice(&x);
        }
        let mut i = (r1 - 1) * PWX_WORDS * 4 / 64;
        salsa20(&mut b[i * 16..i * 16 + 16], 2);
        i += 1;
        while i < 2 * r {
            let (prev, cur) = b.split_at_mut(i * 16);
            xor(&mut cur[..16], &prev[(i - 1) * 16..]);
            salsa20(&mut cur[..16], 2);
            i += 1;
        }
    }
}

fn integerify(x: &[u32], r: usize) -> u64 {
    let last = &x[(2 * r - 1) * 16..];
    ((last[13] as u64) << 32) | last[0] as u64
}

/// The largest power of two not above `x` (yescrypt's `p2floor`, kdf.rs and `wrap`).
pub(crate) fn p2floor(mut x: u64) -> u64 {
    while x & (x - 1) != 0 {
        x &= x - 1;
    }
    x
}

fn wrap(x: u64, i: u64) -> u64 {
    let n = p2floor(i);
    (x & (n - 1)) + (i - n)
}

fn shuffle_in(x: &mut [u32], b: &[u32]) {
    for k in 0..x.len() / 16 {
        for i in 0..16 {
            x[k * 16 + i] = b[k * 16 + (i * 5 % 16)];
        }
    }
}

fn shuffle_out(b: &mut [u32], x: &[u32]) {
    for k in 0..x.len() / 16 {
        for i in 0..16 {
            b[k * 16 + (i * 5 % 16)] = x[k * 16 + i];
        }
    }
}

fn mix(x: &mut [u32], y: &mut [u32], r: usize, pwx: Option<&mut Pwx>) {
    match pwx {
        Some(c) => c.blockmix(x, r),
        None => blockmix_salsa8(x, y, r),
    }
}

/// SMix1 over `n` blocks of `v`; `rw`: YESCRYPT_RW's extra reads.
pub fn smix1(b: &mut [u32], r: usize, n: u64, rw: bool, v: &mut [u32], mut pwx: Option<&mut Pwx>) {
    let s = 32 * r;
    let (mut x, mut y) = (vec![0u32; s], vec![0u32; s]);
    shuffle_in(&mut x, &b[..s]);
    for i in 0..n {
        let at = i as usize * s;
        v[at..at + s].copy_from_slice(&x);
        if rw && i > 1 {
            let j = wrap(integerify(&x, r), i) as usize;
            xor(&mut x, &v[j * s..(j + 1) * s]);
        }
        mix(&mut x, &mut y, r, pwx.as_deref_mut());
    }
    shuffle_out(&mut b[..s], &x);
}

/// SMix2 with `nloop` rounds over the first `n` (a power of two) blocks of `v`.
pub fn smix2(b: &mut [u32], r: usize, n: u64, nloop: u64, rw: bool, v: &mut [u32], mut pwx: Option<&mut Pwx>) {
    let s = 32 * r;
    let (mut x, mut y) = (vec![0u32; s], vec![0u32; s]);
    shuffle_in(&mut x, &b[..s]);
    for _ in 0..nloop {
        let j = (integerify(&x, r) & (n - 1)) as usize;
        let vj = &mut v[j * s..(j + 1) * s];
        xor(&mut x, vj);
        if rw {
            vj.copy_from_slice(&x);
        }
        mix(&mut x, &mut y, r, pwx.as_deref_mut());
    }
    shuffle_out(&mut b[..s], &x);
}
