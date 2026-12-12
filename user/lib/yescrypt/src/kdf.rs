//! yescrypt_kdf and its body (yescrypt-ref.c): the pre-hash for large N, PBKDF2 around SMix, and the SCRAM-like
//! final steps.

use crate::mix::{Pwx, S_WORDS, p2floor, smix1, smix2};
use ring::{digest, hmac, pbkdf2};

pub const RW: u32 = 0x002;
/// ROUNDS_6 | GATHER_4 | SIMPLE_2 | SBOX_12K: the one pwxform flavour libxcrypt builds.
pub const RW_FLAVOR: u32 = 0x004 | 0x010 | 0x020 | 0x080;
pub const RW_FLAVOR_MASK: u32 = 0x3fc;
const PREHASH: u32 = 0x1000_0000;

/// The parameters of a `$y$` setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    pub flags: u32,
    pub n: u64,
    pub r: u32,
    pub p: u32,
    pub t: u32,
}

/// Why a setting cannot be hashed (libxcrypt answers these with an error too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not the RW flavour with the 12K S-boxes (classic scrypt and WORM are not offered for passwords here).
    Flavour,
    /// N, r or p out of the range the memory may hold.
    Size,
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let k = hmac::Key::new(hmac::HMAC_SHA256, key);
    let mut out = [0u8; 32];
    out.copy_from_slice(hmac::sign(&k, msg).as_ref());
    out
}

fn pbkdf2_sha256(pw: &[u8], salt: &[u8], out: &mut [u8]) {
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, core::num::NonZeroU32::MIN, salt, pw, out);
}

fn words(b: &[u8]) -> Vec<u32> {
    b.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect()
}

fn bytes(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// `smix` for the RW flavour (the only one offered).
fn smix(b: &mut [u32], prm: &Params, v: &mut [u32], pwx: &mut [Pwx], passwd: &mut [u8; 32]) {
    let (r, n, p, t) = (prm.r as usize, prm.n, prm.p, prm.t);
    let s = 32 * r;
    let mut nchunk = n / p as u64;
    let mut nloop_all = nchunk;
    if t <= 1 {
        if t != 0 {
            nloop_all *= 2;
        }
        nloop_all = nloop_all.div_ceil(3);
    } else {
        nloop_all *= (t - 1) as u64;
    }
    let mut nloop_rw = nloop_all / p as u64;
    nchunk &= !1;
    nloop_all = (nloop_all + 1) & !1;
    nloop_rw = (nloop_rw + 1) & !1;
    let mut vchunk = 0u64;
    for i in 0..p as usize {
        let np = if i < p as usize - 1 { nchunk } else { n - vchunk };
        let bp = &mut b[i * s..(i + 1) * s];
        let vp = &mut v[vchunk as usize * s..];
        let c = &mut pwx[i];
        smix1(bp, 1, (S_WORDS / 32) as u64, false, &mut c.s, None);
        c.arm();
        if i == 0 {
            *passwd = hmac_sha256(&bytes(&bp[s - 16..]), passwd);
        }
        smix1(bp, r, np, true, vp, Some(c));
        smix2(bp, r, p2floor(np), nloop_rw, true, vp, Some(c));
        vchunk += nchunk;
    }
    for (i, c) in pwx.iter_mut().enumerate() {
        smix2(&mut b[i * s..(i + 1) * s], r, n, nloop_all - nloop_rw, false, v, Some(c));
    }
}

fn body(passwd: &[u8], salt: &[u8], prm: &Params, out: &mut [u8; 32]) -> Result<(), Refused> {
    if prm.flags & !PREHASH & !(RW | RW_FLAVOR_MASK) != 0 || prm.flags & RW_FLAVOR_MASK != RW_FLAVOR || prm.flags & RW == 0 {
        return Err(Refused::Flavour);
    }
    let (n, r, p) = (prm.n, prm.r as usize, prm.p);
    if n < 4 || n & (n - 1) != 0 || r == 0 || p == 0 || (n / p as u64) < 2 {
        return Err(Refused::Size);
    }
    let v_words = (n as usize).checked_mul(32 * r).ok_or(Refused::Size)?;
    let b_bytes = 128usize.checked_mul(r).and_then(|x| x.checked_mul(p as usize)).ok_or(Refused::Size)?;
    let mut v = Vec::new();
    v.try_reserve_exact(v_words).map_err(|_| Refused::Size)?;
    v.resize(v_words, 0u32);
    let key: &[u8] = if prm.flags & PREHASH != 0 { b"yescrypt-prehash" } else { b"yescrypt" };
    let mut pw = hmac_sha256(key, passwd);
    let mut braw = vec![0u8; b_bytes];
    pbkdf2_sha256(&pw, salt, &mut braw);
    pw.copy_from_slice(&braw[..32]);
    let mut b = words(&braw);
    let mut pwx: Vec<Pwx> = (0..p).map(|_| Pwx::new()).collect();
    smix(&mut b, prm, &mut v, &mut pwx, &mut pw);
    pbkdf2_sha256(&pw, &bytes(&b), out);
    if prm.flags & PREHASH == 0 {
        let client = hmac_sha256(out, b"Client Key");
        out.copy_from_slice(digest::digest(&digest::SHA256, &client).as_ref());
    }
    Ok(())
}

/// `yescrypt_kdf` with a 32-byte result (what `$y$` stores).
pub fn kdf(passwd: &[u8], salt: &[u8], prm: &Params) -> Result<[u8; 32], Refused> {
    let mut out = [0u8; 32];
    let n_per = prm.n / prm.p.max(1) as u64;
    if prm.flags & RW != 0 && prm.p >= 1 && n_per >= 0x100 && n_per * prm.r as u64 >= 0x20000 {
        let pre = Params { flags: prm.flags | PREHASH, n: prm.n >> 6, t: 0, ..*prm };
        let mut dk = [0u8; 32];
        body(passwd, salt, &pre, &mut dk)?;
        body(&dk, salt, prm, &mut out)?;
    } else {
        body(passwd, salt, prm, &mut out)?;
    }
    Ok(out)
}
