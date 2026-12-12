//! The checked PNG reader: only what `encode` writes (8-bit RGB, no interlace, the chunks IHDR, tEXt, IDAT, IEND),
//! every length and CRC checked, the picture data inflated into one buffer of exactly the size the header names and
//! unfiltered in it. A PNG is input here (the boot screen reads one from the initramfs): anything else is refused
//! with a plain reason, never a panic, and no allocation is larger than the header's picture or than its data can
//! inflate to.

use crate::encode::crc32;
use alloc::vec::Vec;

pub const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// The largest side the reader takes (the header's numbers are input).
const SIDE_MOST: u32 = 1 << 15;
/// The reader's words a caller tells apart: no memory is the machine's, not the file's fault.
pub const NO_MEMORY: &str = "no memory for the picture";
/// A header whose picture is more than its data can inflate to: refused before any buffer is asked for.
pub const TOO_BIG: &str = "the header's size is more than its data can hold";

/// A PNG's chunks, checked; the picture is read by `rgb`.
#[derive(Debug)]
pub struct Png<'a> {
    pub width: u32,
    pub height: u32,
    texts: Vec<(&'a [u8], &'a [u8])>,
    idat: Vec<&'a [u8]>,
}

fn be(b: &[u8], at: usize) -> Option<u32> {
    let w = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([w[0], w[1], w[2], w[3]]))
}

fn push<T>(v: &mut Vec<T>, x: T) -> Result<(), &'static str> {
    v.try_reserve(1).map_err(|_| "no memory for the chunk list")?;
    v.push(x);
    Ok(())
}

/// The chunks of `png`. Err: why it is no PNG this reader takes.
pub fn parse(png: &[u8]) -> Result<Png<'_>, &'static str> {
    if png.get(..8) != Some(SIGNATURE.as_slice()) {
        return Err("no PNG signature");
    }
    let mut p = Png { width: 0, height: 0, texts: Vec::new(), idat: Vec::new() };
    let (mut at, mut idat_done, mut first) = (8usize, false, true);
    loop {
        let len = be(png, at).ok_or("cut off")? as usize;
        if len > i32::MAX as usize {
            return Err("a chunk longer than PNG allows");
        }
        let ty = png.get(at + 4..at + 8).ok_or("cut off")?;
        let data = png.get(at + 8..(at + 8).checked_add(len).ok_or("cut off")?).ok_or("cut off")?;
        if be(png, at + 8 + len).ok_or("cut off")? != crc32(&[ty, data]) {
            return Err("bad chunk CRC");
        }
        if first != (ty == b"IHDR") {
            return Err("the header is not the first chunk");
        }
        if !p.idat.is_empty() && ty != b"IDAT" {
            idat_done = true;
        }
        match ty {
            b"IHDR" if first => header(&mut p, data)?,
            b"tEXt" => {
                let nul = data.iter().position(|b| *b == 0).ok_or("a text chunk without its keyword")?;
                if nul == 0 || nul > 79 {
                    return Err("a text chunk's keyword is not 1 to 79 bytes");
                }
                push(&mut p.texts, (&data[..nul], &data[nul + 1..]))?;
            }
            b"IDAT" if idat_done => return Err("the picture data is not in one run of chunks"),
            b"IDAT" => push(&mut p.idat, data)?,
            b"IEND" => {
                if len != 0 {
                    return Err("the end chunk has data");
                }
                if at + 12 != png.len() {
                    return Err("data after the end chunk");
                }
                break;
            }
            _ => return Err("a chunk other than IHDR, tEXt, IDAT and IEND"),
        }
        first = false;
        at += 12 + len;
    }
    if p.idat.is_empty() {
        return Err("no picture data");
    }
    Ok(p)
}

fn header(p: &mut Png<'_>, d: &[u8]) -> Result<(), &'static str> {
    if d.len() != 13 {
        return Err("the header is not 13 bytes");
    }
    let (w, h) = (be(d, 0).unwrap_or(0), be(d, 4).unwrap_or(0));
    if w == 0 || h == 0 || w > SIDE_MOST || h > SIDE_MOST {
        return Err("no size or a side above 32768");
    }
    match (d[8], d[9]) {
        (8, 2) => {}
        (8, _) => return Err("not RGB without alpha (colour type 2)"),
        _ => return Err("not 8 bits per channel"),
    }
    if d[10] != 0 || d[11] != 0 {
        return Err("an unknown compression or filter method");
    }
    if d[12] != 0 {
        return Err("interlaced");
    }
    (p.width, p.height) = (w, h);
    Ok(())
}

impl<'a> Png<'a> {
    /// The text of the first tEXt chunk with keyword `key` (ASCII only).
    pub fn text(&self, key: &str) -> Option<&'a str> {
        let (_, t) = self.texts.iter().find(|(k, _)| *k == key.as_bytes())?;
        core::str::from_utf8(t).ok().filter(|s| s.is_ascii())
    }

    /// The picture as RGB bytes, rows top to bottom (3 * width * height bytes).
    pub fn rgb(&self) -> Result<Vec<u8>, &'static str> {
        let stride = self.width as usize * 3;
        let raw_len = (stride + 1).checked_mul(self.height as usize).ok_or("the picture is too large")?;
        // Deflate makes at most 1032 bytes of one: a header bigger than its data can be is refused before the buffer.
        let packed: usize = self.idat.iter().map(|d| d.len()).sum();
        if raw_len > packed.saturating_mul(1032).saturating_add(64) {
            return Err(TOO_BIG);
        }
        let mut raw = Vec::new();
        raw.try_reserve_exact(raw_len).map_err(|_| NO_MEMORY)?;
        raw.resize(raw_len, 0);
        let n = miniz_oxide::inflate::decompress_slice_iter_to_slice(&mut raw, self.idat.iter().copied(), true, false)
            .map_err(|e| match e {
                miniz_oxide::inflate::TINFLStatus::HasMoreOutput => "more picture data than the header's size",
                miniz_oxide::inflate::TINFLStatus::Adler32Mismatch => "bad zlib checksum",
                _ => "bad zlib stream",
            })?;
        if n != raw_len {
            return Err("less picture data than the header's size");
        }
        unfilter(&mut raw, stride, self.height as usize)?;
        raw.truncate(stride * self.height as usize);
        Ok(raw)
    }
}

/// Undoes the row filters in place: row y's `1 + stride` filtered bytes become its `stride` bytes at `y * stride`.
/// Each byte written lies before every filtered byte still to be read, and the row above is already whole.
fn unfilter(raw: &mut [u8], stride: usize, height: usize) -> Result<(), &'static str> {
    for y in 0..height {
        let (src, dst) = (y * (stride + 1), y * stride);
        let f = raw[src];
        for x in 0..stride {
            let v = raw[src + 1 + x];
            let a = if x >= 3 { raw[dst + x - 3] as i16 } else { 0 };
            let b = if y > 0 { raw[dst - stride + x] as i16 } else { 0 };
            let c = if x >= 3 && y > 0 { raw[dst - stride + x - 3] as i16 } else { 0 };
            let pred = match f {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
                }
                _ => return Err("an unknown row filter"),
            };
            raw[dst + x] = v.wrapping_add(pred as u8);
        }
    }
    Ok(())
}

/// Reads a PNG as `encode_rgb` writes it back into (width, height, RGB bytes).
pub fn decode_rgb(png: &[u8]) -> Result<(u32, u32, Vec<u8>), &'static str> {
    let p = parse(png)?;
    Ok((p.width, p.height, p.rgb()?))
}
