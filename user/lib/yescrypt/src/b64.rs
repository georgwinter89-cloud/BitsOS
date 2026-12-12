//! yescrypt's own base-64 (yescrypt-common.c `encode64`, `decode64`, `encode64_uint32`, `decode64_uint32`): the
//! crypt alphabet, little-endian 6-bit groups, and the variable-length number encoding of the parameters.

const ITOA64: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn atoi64(c: u8) -> Option<u32> {
    ITOA64.iter().position(|&x| x == c).map(|i| i as u32)
}

/// `encode64`: groups of up to three bytes, low bits first.
pub fn encode(src: &[u8]) -> String {
    let mut out = String::new();
    for chunk in src.chunks(3) {
        let mut value = 0u32;
        for (i, b) in chunk.iter().enumerate() {
            value |= (*b as u32) << (8 * i);
        }
        for _ in 0..(chunk.len() * 8).div_ceil(6) {
            out.push(ITOA64[(value & 0x3f) as usize] as char);
            value >>= 6;
        }
    }
    out
}

/// `decode64`: the inverse of `encode`; a group of one character, a bad character or bits beyond the last whole
/// byte make it fail (None), as libxcrypt's.
pub fn decode(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for chunk in src.chunks(4) {
        let mut value = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            value |= atoi64(*c)? << (6 * i);
        }
        let bits = chunk.len() as u32 * 6;
        if bits < 12 {
            return None;
        }
        let bytes = bits / 8;
        for _ in 0..bytes {
            out.push(value as u8);
            value >>= 8;
        }
        if value != 0 {
            return None;
        }
    }
    Some(out)
}

/// `encode64_uint32`: `src` (at least `min`) in one or more characters.
pub fn encode_u32(mut src: u32, min: u32) -> Option<String> {
    src = src.checked_sub(min)?;
    let (mut start, mut end, mut chars, mut bits) = (0u32, 47u32, 1u32, 0u32);
    loop {
        let count = (end + 1 - start) << bits;
        if src < count {
            break;
        }
        if start >= 63 {
            return None;
        }
        start = end + 1;
        end = start + (62 - end) / 2;
        src -= count;
        chars += 1;
        bits += 6;
    }
    let mut out = String::new();
    out.push(ITOA64[(start + (src >> bits)) as usize] as char);
    for _ in 1..chars {
        bits -= 6;
        out.push(ITOA64[((src >> bits) & 0x3f) as usize] as char);
    }
    Some(out)
}

/// `decode64_uint32`: one number at the start of `src` and the rest.
pub fn decode_u32(src: &[u8], min: u32) -> Option<(u32, &[u8])> {
    let (&first, mut rest) = src.split_first()?;
    let mut c = atoi64(first)?;
    let (mut start, mut end, mut chars, mut bits) = (0u32, 47u32, 1u32, 0u32);
    let mut dst = min as u64;
    while c > end {
        dst += ((end + 1 - start) as u64) << bits;
        start = end + 1;
        end = start + (62 - end) / 2;
        chars += 1;
        bits += 6;
    }
    dst += ((c - start) as u64) << bits;
    for _ in 1..chars {
        let (&n, r) = rest.split_first()?;
        c = atoi64(n)?;
        rest = r;
        bits -= 6;
        dst += (c as u64) << bits;
    }
    Some((u32::try_from(dst).ok()?, rest))
}
