//! The PNG writer (MCP `screen`, V2-PLAN §6; the boot screen's still pictures, AS-4): 8-bit RGB, one IDAT, zlib by
//! `deflate.rs` (why not miniz_oxide's deflate: see there), text chunks after the header.
//! Rows are filtered and compressed as they come, so only the compressed picture is ever held in full. Scalar on
//! purpose (R10: no SSE/AVX in the kernel; a vector filter belongs in hal's guarded SIMD sections, KS-1).
//!
//! Filter: per row the better of Sub and Up (the smaller sum of bytes, as signed distance from zero, libpng's
//! heuristic restricted to the two filters that turn a screen's flat areas and repeated rows into zeros).
//! A console picture compresses to a few per cent of its raw size.

use crate::deflate::Deflater;
use alloc::vec::Vec;

/// Filtered rows are handed to the compressor in pieces of about this size (fewer calls, small buffer).
pub(crate) const BATCH: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngError {
    /// The compressed picture grew past `limit` bytes after `rows` of the rows.
    TooBig { rows: u32, bytes: usize },
    /// Zero or absurd size (the caller checks first; never a panic).
    BadSize,
    /// The heap could not hold the encoder's buffers or the growing PNG (every allocation here is fallible, so a
    /// large `screen` on a short heap is an answer, not the kernel's allocation-failure path).
    NoMemory,
}

/// `Vec` with room for `n` bytes, or NoMemory.
fn buffer(n: usize) -> Result<Vec<u8>, PngError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| PngError::NoMemory)?;
    Ok(v)
}

fn reserve(v: &mut Vec<u8>, n: usize) -> Result<(), PngError> {
    v.try_reserve(n).map_err(|_| PngError::NoMemory)
}

/// CRC-32 (ISO-HDLC, as PNG wants), table built at compile time.
const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
};

pub fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for p in parts {
        for &b in *p {
            c = CRC_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(ty);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[ty, data]).to_be_bytes());
}

/// Writes the filter byte and the filtered row into `dst` (`1 + cur.len()` bytes). `prev` is the row above
/// (zeros for the first row).
fn filter_row(cur: &[u8], prev: &[u8], dst: &mut Vec<u8>) {
    // Sum of |byte as i8| for Sub and Up, the cheap estimate of how well the row compresses.
    let (mut sub, mut up) = (0u64, 0u64);
    for i in 0..cur.len() {
        let left = if i >= 3 { cur[i - 3] } else { 0 };
        sub += (cur[i].wrapping_sub(left) as i8).unsigned_abs() as u64;
        up += (cur[i].wrapping_sub(prev[i]) as i8).unsigned_abs() as u64;
    }
    if up <= sub {
        dst.push(2);
        dst.extend(cur.iter().zip(prev).map(|(c, p)| c.wrapping_sub(*p)));
    } else {
        dst.push(1);
        dst.extend_from_slice(&cur[..cur.len().min(3)]);
        dst.extend(cur.iter().skip(3).zip(cur.iter()).map(|(c, l)| c.wrapping_sub(*l)));
    }
}

/// Encodes a `width` x `height` RGB picture. `row(y, buf)` fills `buf` (3 * width bytes) with row `y`. Fails with
/// `TooBig` as soon as the PNG would exceed `limit` bytes (so a hopeless picture costs little time).
pub fn encode_rgb(width: u32, height: u32, limit: usize, row: impl FnMut(u32, &mut [u8])) -> Result<Vec<u8>, PngError> {
    encode_rgb_text(width, height, limit, &[], row)
}

/// `encode_rgb` with one tEXt chunk per (keyword, text) after the header (Latin-1 by the PNG standard: the caller
/// gives ASCII; `decode::Png::text` reads them back).
pub fn encode_rgb_text(width: u32, height: u32, limit: usize, texts: &[(&str, &str)], mut row: impl FnMut(u32, &mut [u8])) -> Result<Vec<u8>, PngError> {
    let stride = (width as usize).checked_mul(3).ok_or(PngError::BadSize)?;
    if width == 0 || height == 0 || width > 1 << 20 || height > 1 << 20 {
        return Err(PngError::BadSize);
    }
    let mut out = buffer((stride * height as usize / 32).clamp(4096, limit.max(4096)))?;
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // colour type RGB; compression, filter, interlace 0
    chunk(&mut out, b"IHDR", &ihdr);
    for (key, text) in texts {
        let mut t = Vec::new();
        t.try_reserve_exact(key.len() + 1 + text.len()).map_err(|_| PngError::NoMemory)?;
        t.extend_from_slice(key.as_bytes());
        t.push(0);
        t.extend_from_slice(text.as_bytes());
        reserve(&mut out, t.len() + 12)?;
        chunk(&mut out, b"tEXt", &t);
    }
    // IDAT length and type now, its length patched at the end (one chunk: no copy of the compressed data).
    let idat_at = out.len();
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(b"IDAT");

    // A piece is at most one batch plus one filtered row (see the loop).
    let piece = BATCH + stride + 1;
    let mut z = Deflater::try_new(piece).ok_or(PngError::NoMemory)?;
    let room = limit.saturating_sub(12 + 4);
    let too_big = |out: &Vec<u8>, rows: u32| if out.len() > room { Err(PngError::TooBig { rows, bytes: out.len() }) } else { Ok(()) };

    let mut cur = buffer(stride)?;
    cur.resize(stride, 0);
    let mut prev = buffer(stride)?;
    prev.resize(stride, 0);
    let mut batch = buffer(piece)?;
    for y in 0..height {
        row(y, &mut cur);
        filter_row(&cur, &prev, &mut batch);
        core::mem::swap(&mut cur, &mut prev);
        if batch.len() >= BATCH {
            reserve(&mut out, Deflater::worst_case(batch.len()))?;
            z.write(&mut out, &batch);
            batch.clear();
            too_big(&out, y + 1)?;
        }
    }
    // The last piece, the end of the stream (end code, Adler-32), the IDAT CRC and IEND.
    reserve(&mut out, Deflater::worst_case(batch.len()) + 64)?;
    z.write(&mut out, &batch);
    z.finish(&mut out);
    too_big(&out, height)?;
    let idat_len = out.len() - idat_at - 8;
    out[idat_at..idat_at + 4].copy_from_slice(&(idat_len as u32).to_be_bytes());
    let crc = crc32(&[&out[idat_at + 4..]]);
    out.extend_from_slice(&crc.to_be_bytes());
    chunk(&mut out, b"IEND", &[]);
    if out.len() > limit {
        return Err(PngError::TooBig { rows: height, bytes: out.len() });
    }
    Ok(out)
}

/// 0x00RRGGBB pixels (the RAM frame's format) to RGB bytes.
pub fn xrgb_to_rgb(src: &[u32], dst: &mut [u8]) {
    for (p, d) in src.iter().zip(dst.as_chunks_mut::<3>().0) {
        d[0] = (p >> 16) as u8;
        d[1] = (p >> 8) as u8;
        d[2] = *p as u8;
    }
}

