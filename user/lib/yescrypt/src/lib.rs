//! yescrypt password hashes in the form Arch's /etc/shadow keeps them (`$y$j9T$<salt>$<hash>`, libxcrypt 4.5.2's
//! default cost). `hash` makes one from a password and random salt bytes, `verify` checks a password against a
//! stored one in constant time. The algorithm follows yescrypt-ref.c 1.1; the host tests hold it to strings
//! libxcrypt made.

#![forbid(unsafe_code)]

mod b64;
mod kdf;
mod mix;

pub use kdf::Refused;
use kdf::{Params, RW, RW_FLAVOR, RW_FLAVOR_MASK};

/// libxcrypt's default cost for `$y$` (crypt_gensalt with count 0): N = 4096, r = 32, p = 1.
pub const DEFAULT: Params = Params { flags: RW | RW_FLAVOR, n: 4096, r: 32, p: 1, t: 0 };
/// crypt_gensalt's salt: 16 random bytes.
pub const SALT_BYTES: usize = 16;
/// The longest salt a setting may carry (libxcrypt's `saltbin`).
const SALT_MAX: usize = 64;

/// Why a stored string is not a usable hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// Not `$y$...$...$...` (another scheme, cut, a bad character).
    Form,
    /// A form libxcrypt would refuse too.
    Refused(Refused),
}

/// `$y$<params>$`: the prefix of a setting. Form: a value `b64::encode_u32` cannot write (none `Params` from
/// `parse` or `DEFAULT` holds).
fn prefix(p: &Params) -> Result<String, Bad> {
    let flavour = if p.flags < RW { p.flags } else { RW + (p.flags >> 2) };
    let mut s = String::from("$y$");
    let mut put = |v: u32, min: u32| b64::encode_u32(v, min).map(|t| s.push_str(&t)).ok_or(Bad::Form);
    put(flavour, 0)?;
    put(p.n.trailing_zeros(), 1)?;
    put(p.r, 1)?;
    let have = u32::from(p.p != 1) | (u32::from(p.t != 0) << 1);
    if have != 0 {
        put(have, 1)?;
        if p.p != 1 {
            put(p.p, 2)?;
        }
        if p.t != 0 {
            put(p.t, 1)?;
        }
    }
    s.push('$');
    Ok(s)
}

/// The parameters and the salt text of a setting or a stored hash, and the stored hash text (empty for a setting).
fn parse(s: &str) -> Result<(Params, &str, &str), Bad> {
    let rest = s.strip_prefix("$y$").ok_or(Bad::Form)?.as_bytes();
    let (flavour, rest) = b64::decode_u32(rest, 0).ok_or(Bad::Form)?;
    let flags = if flavour < RW {
        flavour
    } else if flavour <= RW + (RW_FLAVOR_MASK >> 2) {
        RW + ((flavour - RW) << 2)
    } else {
        return Err(Bad::Form);
    };
    let (n_log2, rest) = b64::decode_u32(rest, 1).ok_or(Bad::Form)?;
    if n_log2 > 63 {
        return Err(Bad::Form);
    }
    let (r, mut rest) = b64::decode_u32(rest, 1).ok_or(Bad::Form)?;
    let mut prm = Params { flags, n: 1u64 << n_log2, r, p: 1, t: 0 };
    if rest.first() != Some(&b'$') {
        let (have, r2) = b64::decode_u32(rest, 1).ok_or(Bad::Form)?;
        rest = r2;
        if have & !3 != 0 {
            // g (hash upgrades) and NROM (a ROM) are not offered.
            return Err(Bad::Refused(Refused::Flavour));
        }
        if have & 1 != 0 {
            (prm.p, rest) = b64::decode_u32(rest, 2).ok_or(Bad::Form)?;
        }
        if have & 2 != 0 {
            (prm.t, rest) = b64::decode_u32(rest, 1).ok_or(Bad::Form)?;
        }
    }
    let rest = core::str::from_utf8(rest.strip_prefix(b"$").ok_or(Bad::Form)?).map_err(|_| Bad::Form)?;
    let (salt, hash) = rest.rsplit_once('$').unwrap_or((rest, ""));
    Ok((prm, salt, hash))
}

fn compute(password: &[u8], prm: &Params, salt_text: &str) -> Result<String, Bad> {
    let salt = b64::decode(salt_text.as_bytes()).filter(|s| s.len() <= SALT_MAX).ok_or(Bad::Form)?;
    let dk = kdf::kdf(password, &salt, prm).map_err(Bad::Refused)?;
    Ok(format!("{}{salt_text}${}", prefix(prm)?, b64::encode(&dk)))
}

/// A new `$y$` hash of `password` at the default cost with `salt` (16 random bytes from the caller's source).
pub fn hash(password: &[u8], salt: &[u8; SALT_BYTES]) -> Result<String, Bad> {
    compute(password, &DEFAULT, &b64::encode(salt))
}

/// `crypt(password, setting)`: the full string for a setting or a stored hash (its hash part is ignored).
pub fn crypt(password: &[u8], setting: &str) -> Result<String, Bad> {
    let (prm, salt, _) = parse(setting)?;
    compute(password, &prm, salt)
}

/// Whether `password` gives `stored`. The comparison takes the same time wherever the strings differ.
pub fn verify(password: &[u8], stored: &str) -> Result<bool, Bad> {
    let (_, _, h) = parse(stored)?;
    if h.is_empty() {
        return Err(Bad::Form);
    }
    let mine = crypt(password, stored)?;
    let (a, b) = (mine.as_bytes(), stored.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u8 | u8::from(a.len() != b.len());
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    Ok(diff == 0)
}
