//! Wave 63 (Georg 28.11.): BitsOS's own JPEG reader, in Rust with nothing from outside, as the library's PNG reader
//! (icon_png). It reads what cameras and the web write: baseline and extended sequential and progressive Huffman
//! JPEG, 8 bits, grey or YCbCr (Adobe's RGB too), any sampling (4:2:0, 4:2:2, 4:4:4), restart markers. Arithmetic
//! coding, lossless, hierarchical, 12 bits and CMYK are refused with a reason. It decodes whole, or an eighth
//! (`Scale::Eighth`), which is all a thumbnail of a photo needs and asks a small part of the memory. How much a
//! decode takes follows from the picture's own header (`need`), never from a fixed pixel limit; the caller weighs
//! it against the memory there is.
//!
//! Where it is like libjpeg(-turbo), and where not, on purpose:
//! - An eighth is libjpeg's 1/8 decode (`djpeg -scale 1/8`, its defaults): each block of a fully sampled
//!   component as its DC alone, a component sampled coarser both ways (the colour of 4:2:0) by a scaled IDCT of
//!   2x2 (or 4x4) samples per block as libjpeg picks it (jdmaster.c), plain upsampling for what is left (libjpeg
//!   does no fancy upsampling at 1/8 either); the progressive AC scans only of such components are read. The
//!   scaled IDCT here is the 8-point basis averaged down, where libjpeg's jidctred.c has its own fixed formulas;
//!   the tests measure an eighth against djpeg's 1/8 decode (at most 1 step apart in the corpus).
//! - Whole, it upsamples as libjpeg's defaults do (fancy, jdsample.c) but uses a float IDCT where libjpeg's
//!   default is its integer one (`djpeg -dct float` is this reader's method): the two are at most 2 steps apart
//!   (measured in the tests), and the float one is the short, plain formula of T.81.
//! - Three components are YCbCr or RGB as libjpeg decides (jdapimin.c): a JFIF marker means YCbCr, else Adobe's
//!   transform flag (0: RGB), else the component ids 'R', 'G', 'B'.
//! - A file cut short, a code no Huffman table has, or a restart marker missing gives no picture, with the
//!   reason, where libjpeg warns, fills the rest (or resyncs at the next restart marker) and its viewers show the
//!   part that decoded. A thumbnail stands for the file: half a picture, the rest filled, would look like a
//!   finished one; the file view keeps the type's icon and says why in the journal, and a file still being
//!   written is tried again once its size or change time moves. A scan whose data meets a marker early goes on
//!   with zeros, as libjpeg's does (T.81 F.2.2.5's padding).

use crate::icon_jpeg_scan::{self as scan, Bits, Dest, Huff};
use crate::icon_png::Rgba;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    Full,
    Eighth,
}

impl Scale {
    /// The output pixels a block of the most finely sampled component gives, each way.
    fn out_per_block(self) -> usize {
        if self == Scale::Full { 8 } else { 1 }
    }
}

/// What the frame header (SOFn) says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub w: u32,
    pub h: u32,
    pub progressive: bool,
    /// Each component's sampling factors (h, v).
    pub sampling: Vec<(u8, u8)>,
}

impl Header {
    /// The picture's size at `s` (an eighth rounds up, as libjpeg's scaled output).
    pub fn size_at(&self, s: Scale) -> (u32, u32) {
        match s {
            Scale::Full => (self.w, self.h),
            Scale::Eighth => (self.w.div_ceil(8), self.h.div_ceil(8)),
        }
    }

    /// The blocks of each component, across and down, padded to whole MCUs.
    fn blocks(&self) -> Vec<(usize, usize)> {
        let (hm, vm) = self.max_sampling();
        let (mx, my) = (self.w.div_ceil(8 * hm as u32) as usize, self.h.div_ceil(8 * vm as u32) as usize);
        self.sampling.iter().map(|&(h, v)| (mx * h as usize, my * v as usize)).collect()
    }

    fn max_sampling(&self) -> (u8, u8) {
        const KEPT: &str = "frame_header keeps 1 or 3 components";
        (self.sampling.iter().map(|s| s.0).max().expect(KEPT), self.sampling.iter().map(|s| s.1).max().expect(KEPT))
    }

    /// Each component's samples per block, each way, at `s`: 8 whole; at an eighth 1, doubled while the
    /// component is sampled coarser by that much again both ways (libjpeg-turbo's jdmaster.c, `_DCT_scaled_size`).
    fn scaled(&self, s: Scale) -> Vec<usize> {
        let (hm, vm) = self.max_sampling();
        let k0 = s.out_per_block();
        self.sampling
            .iter()
            .map(|&(h, v)| {
                let mut k = k0;
                while k < 8 && (hm as usize * k0) % (h as usize * k * 2) == 0 && (vm as usize * k0) % (v as usize * k * 2) == 0 {
                    k *= 2;
                }
                k
            })
            .collect()
    }
}

/// The coefficients a component keeps per block: the DC alone where it gives one sample per block, else all 64.
fn kept(k: usize) -> usize {
    if k == 1 { 1 } else { 64 }
}

/// The bytes a decode at `s` allocates: each component's coefficients and samples, and the RGBA output.
pub fn need(h: &Header, s: Scale) -> u64 {
    let comps: u64 = h
        .blocks()
        .iter()
        .zip(h.scaled(s))
        .map(|(&(x, y), k)| {
            let blocks = x as u64 * y as u64;
            blocks * kept(k) as u64 * 2 + blocks * (k * k) as u64
        })
        .sum();
    let (w, hh) = h.size_at(s);
    comps + w as u64 * hh as u64 * 4
}

/// The frame header, read before anything is decoded (the markers up to SOFn).
pub fn header(b: &[u8]) -> Result<Header, String> {
    let mut at = start(b)?;
    loop {
        let (m, seg) = segment(b, &mut at)?;
        match m {
            0xC0..=0xC2 => return frame_header(seg, m == 0xC2),
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return Err(refused_coding(m)),
            0xDA | 0xD9 => return Err("kein Bildkopf vor den Bilddaten".into()),
            _ => {}
        }
    }
}

fn refused_coding(m: u8) -> String {
    let what = match m {
        0xC3 | 0xC7 | 0xCB | 0xCF => "verlustfrei",
        0xC9..=0xCB | 0xCD..=0xCF => "arithmetisch kodiert",
        _ => "hierarchisch",
    };
    format!("ein JPEG, das {what} ist, liest BitsOS nicht")
}

/// After the start marker.
fn start(b: &[u8]) -> Result<usize, String> {
    if b.get(..2) != Some(&[0xFF, 0xD8]) { Err("kein JPEG".into()) } else { Ok(2) }
}

/// The next marker and its segment's body (empty for the markers without one); `at` moves past it.
fn segment<'a>(b: &'a [u8], at: &mut usize) -> Result<(u8, &'a [u8]), String> {
    while *at < b.len() && b[*at] != 0xFF {
        *at += 1;
    }
    while *at < b.len() && b[*at] == 0xFF {
        *at += 1;
    }
    let m = *b.get(*at).ok_or("das JPEG ist abgeschnitten")?;
    *at += 1;
    if matches!(m, 0x01 | 0xD0..=0xD9) {
        return Ok((m, &[]));
    }
    let len = b.get(*at..*at + 2).map(|l| u16::from_be_bytes([l[0], l[1]]) as usize).ok_or("das JPEG ist abgeschnitten")?;
    let body = b.get(*at + 2..*at + len).filter(|_| len >= 2).ok_or("das JPEG ist abgeschnitten")?;
    *at += len;
    Ok((m, body))
}

fn frame_header(s: &[u8], progressive: bool) -> Result<Header, String> {
    let short = || "ein zu kurzer Bildkopf".to_string();
    if *s.first().ok_or_else(short)? != 8 {
        return Err("nur JPEG mit 8 Bit liest BitsOS".into());
    }
    let h = u16::from_be_bytes([*s.get(1).ok_or_else(short)?, *s.get(2).ok_or_else(short)?]) as u32;
    let w = u16::from_be_bytes([*s.get(3).ok_or_else(short)?, *s.get(4).ok_or_else(short)?]) as u32;
    let n = *s.get(5).ok_or_else(short)? as usize;
    if w == 0 || h == 0 {
        return Err("ein Bild ohne Größe im Kopf".into());
    }
    if !matches!(n, 1 | 3) {
        return Err(format!("ein JPEG mit {n} Farbkanälen (CMYK) liest BitsOS nicht"));
    }
    if s.len() < 6 + 3 * n {
        return Err(short());
    }
    let mut sampling = Vec::new();
    for i in 0..n {
        let f = *s.get(7 + 3 * i).ok_or_else(short)?;
        let (hs, vs) = (f >> 4, f & 15);
        if !(1..=4).contains(&hs) || !(1..=4).contains(&vs) {
            return Err("ein unmögliches Abtastverhältnis".into());
        }
        sampling.push((hs, vs));
    }
    Ok(Header { w, h, progressive, sampling })
}

/// One component while it is decoded.
struct Comp {
    id: u8,
    h: usize,
    v: usize,
    q: usize,
    /// Samples per block each way at the decode's scale, and the coefficients it keeps per block (`kept`).
    k: usize,
    per: usize,
    /// Blocks across and down (padded to MCUs), and its coefficients (`per` each).
    bw: usize,
    bh: usize,
    coef: Vec<i16>,
    pred: i32,
}

struct Decoder<'a> {
    b: &'a [u8],
    scale: Scale,
    head: Option<Header>,
    comps: Vec<Comp>,
    quant: [[u16; 64]; 4],
    dc: [Option<Huff>; 4],
    ac: [Option<Huff>; 4],
    restart: usize,
    /// Adobe's APP14 transform flag: 0 means the three components are RGB, not YCbCr.
    adobe: Option<u8>,
    /// A JFIF marker (APP0) was read: YCbCr, whatever else the file says.
    jfif: bool,
    scans: usize,
}

/// The picture at `s`, straight RGBA.
pub fn decode(b: &[u8], s: Scale) -> Result<Rgba, String> {
    decoded(b, s)?.pixels()
}

/// Every segment read and every scan decoded into the components' coefficients.
fn decoded(b: &[u8], s: Scale) -> Result<Decoder<'_>, String> {
    let mut d = Decoder { b, scale: s, head: None, comps: Vec::new(), quant: [[1; 64]; 4], dc: Default::default(), ac: Default::default(), restart: 0, adobe: None, jfif: false, scans: 0 };
    let mut at = start(b)?;
    loop {
        let (m, seg) = segment(b, &mut at)?;
        match m {
            0xD9 => break,
            0xC0..=0xC2 => d.frame(seg, m == 0xC2)?,
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return Err(refused_coding(m)),
            0xC4 => d.huffman(seg)?,
            0xDB => d.quantisation(seg)?,
            0xDD => d.restart = u16::from_be_bytes([*seg.first().ok_or("DRI zu kurz")?, *seg.get(1).ok_or("DRI zu kurz")?]) as usize,
            0xE0 if seg.starts_with(b"JFIF\0") => d.jfif = true,
            0xEE if seg.starts_with(b"Adobe") => d.adobe = seg.get(11).copied(),
            0xDA => at = d.scan(seg, at)?,
            _ => {}
        }
    }
    if d.scans == 0 {
        return Err("ein JPEG ohne Bilddaten".into());
    }
    Ok(d)
}

impl Decoder<'_> {
    fn frame(&mut self, seg: &[u8], progressive: bool) -> Result<(), String> {
        if self.head.is_some() {
            return Err("ein JPEG mit zwei Bildköpfen".into());
        }
        let h = frame_header(seg, progressive)?;
        for (i, (((x, y), &(hs, vs)), k)) in h.blocks().into_iter().zip(&h.sampling).zip(h.scaled(self.scale)).enumerate() {
            let q = (seg[8 + 3 * i] & 3) as usize;
            let per = kept(k);
            let coef = vec![0i16; x * y * per];
            self.comps.push(Comp { id: seg[6 + 3 * i], h: hs as usize, v: vs as usize, q, k, per, bw: x, bh: y, coef, pred: 0 });
        }
        self.head = Some(h);
        Ok(())
    }

    fn huffman(&mut self, mut seg: &[u8]) -> Result<(), String> {
        while !seg.is_empty() {
            let short = || "eine zu kurze Huffman-Tabelle".to_string();
            let (class, id) = (seg[0] >> 4, (seg[0] & 15) as usize);
            let counts: [u8; 16] = seg.get(1..17).ok_or_else(short)?.try_into().map_err(|_| short())?;
            let n: usize = counts.iter().map(|&c| c as usize).sum();
            let values = seg.get(17..17 + n).ok_or_else(short)?.to_vec();
            let t = Huff::new(&counts, values)?;
            match (class, id) {
                (0, 0..=3) => self.dc[id] = Some(t),
                (1, 0..=3) => self.ac[id] = Some(t),
                _ => return Err("eine Huffman-Tabelle mit falscher Nummer".into()),
            }
            seg = &seg[17 + n..];
        }
        Ok(())
    }

    fn quantisation(&mut self, mut seg: &[u8]) -> Result<(), String> {
        while !seg.is_empty() {
            let (wide, id) = (seg[0] >> 4 == 1, (seg[0] & 15) as usize);
            let size = if wide { 128 } else { 64 };
            let body = seg.get(1..1 + size).ok_or("eine zu kurze Quantisierungstabelle")?;
            let t = self.quant.get_mut(id).ok_or("eine Quantisierungstabelle mit falscher Nummer")?;
            for (k, &natural) in scan::ZIGZAG.iter().enumerate() {
                t[natural] = if wide { u16::from_be_bytes([body[2 * k], body[2 * k + 1]]) } else { body[k] as u16 };
            }
            seg = &seg[1 + size..];
        }
        Ok(())
    }

    /// One scan: its header, then its entropy-coded data from `at`; where the next marker is.
    fn scan(&mut self, seg: &[u8], at: usize) -> Result<usize, String> {
        let head = self.head.clone().ok_or("Bilddaten vor dem Bildkopf")?;
        let short = || "ein zu kurzer Scan-Kopf".to_string();
        let n = *seg.first().ok_or_else(short)? as usize;
        let mut sel = Vec::new();
        for i in 0..n {
            let (id, t) = (*seg.get(1 + 2 * i).ok_or_else(short)?, *seg.get(2 + 2 * i).ok_or_else(short)?);
            let c = self.comps.iter().position(|c| c.id == id).ok_or("ein Scan nennt einen unbekannten Kanal")?;
            sel.push((c, (t >> 4) as usize & 3, (t & 15) as usize & 3));
        }
        let p = seg.get(1 + 2 * n..4 + 2 * n).ok_or_else(short)?;
        let (ss, se, ah, al) = (p[0] as usize, p[1] as usize, p[2] >> 4, p[2] & 15);
        self.scans += 1;
        if head.progressive && ss > 0 && n != 1 {
            return Err("ein AC-Scan über mehrere Kanäle".into());
        }
        // A component that keeps its DC alone (an eighth) needs no AC band: the scan is passed over whole.
        if head.progressive && ss > 0 && self.comps[sel[0].0].per == 1 {
            return Ok(scan::next_marker(self.b, at));
        }
        for c in &mut self.comps {
            c.pred = 0;
        }
        let mut bits = Bits::new(self.b, at);
        let (hm, vm) = head.max_sampling();
        let (hm, vm) = (hm as usize, vm as usize);
        // A single component's scan goes over its own blocks (as many as its samples need), not whole MCUs; an
        // interleaved one over the MCUs, each with its components' blocks in order.
        let (across, total) = if n == 1 {
            let c = &self.comps[sel[0].0];
            let across = (head.w as usize * c.h).div_ceil(hm).div_ceil(8);
            (across, across * (head.h as usize * c.v).div_ceil(vm).div_ceil(8))
        } else {
            let (mx, my) = (head.w.div_ceil(8 * hm as u32) as usize, head.h.div_ceil(8 * vm as u32) as usize);
            (mx, mx * my)
        };
        let kind = (head.progressive, ss, se, ah, al);
        let mut eob = 0u32;
        for i in 0..total {
            // The file ended: the rest would decode the zeros that follow, and the scan is refused anyway.
            if bits.cut {
                break;
            }
            if self.restart > 0 && i > 0 && i % self.restart == 0 {
                bits.restart()?;
                eob = 0;
                for c in &mut self.comps {
                    c.pred = 0;
                }
            }
            let (x0, y0) = (i % across, i / across);
            if n == 1 {
                self.block(&mut bits, sel[0], (x0, y0), kind, &mut eob)?;
                continue;
            }
            for &one in &sel {
                let (ch, cv) = (self.comps[one.0].h, self.comps[one.0].v);
                for v in 0..cv {
                    for h in 0..ch {
                        self.block(&mut bits, one, (x0 * ch + h, y0 * cv + v), kind, &mut eob)?;
                    }
                }
            }
        }
        if bits.cut {
            return Err("das JPEG ist abgeschnitten".into());
        }
        Ok(scan::next_marker(self.b, bits.pos))
    }

    fn block(&mut self, bits: &mut Bits, (c, td, ta): (usize, usize, usize), (x, y): (usize, usize), (prog, ss, se, ah, al): (bool, usize, usize, u8, u8), eob: &mut u32) -> Result<(), String> {
        let comp = &mut self.comps[c];
        let per = comp.per;
        let at = (y * comp.bw + x) * per;
        let blk = &mut comp.coef[at..at + per];
        fn table(t: &Option<Huff>) -> Result<&Huff, String> {
            t.as_ref().ok_or_else(|| "ein Scan ohne seine Huffman-Tabelle".to_string())
        }
        if !prog {
            let out = if per == 1 { Dest::Dc(&mut blk[0]) } else { Dest::All(blk) };
            return scan::sequential(bits, table(&self.dc[td])?, table(&self.ac[ta])?, &mut comp.pred, out);
        }
        if ss == 0 {
            return scan::dc_progressive(bits, self.dc[td].as_ref(), &mut comp.pred, ah, al, &mut blk[0]);
        }
        scan::ac_progressive(bits, table(&self.ac[ta])?, (ss, se), (ah, al), eob, blk)
    }

    /// Three components as RGB, not YCbCr, as libjpeg decides (jdapimin.c, default_decompress_parms).
    fn rgb(&self) -> bool {
        self.comps.len() == 3
            && !self.jfif
            && match self.adobe {
                Some(transform) => transform == 0,
                None => self.comps.iter().map(|c| c.id).eq(*b"RGB"),
            }
    }

    /// The coefficients as pixels: each component's samples (its scaled inverse DCT), upsampled as libjpeg does
    /// (`Up`), YCbCr to RGB.
    fn pixels(&self) -> Result<Rgba, String> {
        let head = self.head.as_ref().ok_or("ein JPEG ohne Bildkopf")?;
        let (w, h) = head.size_at(self.scale);
        let (hm, vm) = head.max_sampling();
        let (hm, vm) = (hm as usize, vm as usize);
        let out = self.scale.out_per_block();
        let samples: Vec<(Vec<u8>, usize)> = self.comps.iter().map(|c| self.samples(c)).collect();
        let planes: Vec<Plane> = self
            .comps
            .iter()
            .zip(&samples)
            .map(|(c, (p, stride))| {
                let (dw, dh) = ((head.w as usize * c.h).div_ceil(hm), (head.h as usize * c.v).div_ceil(vm));
                let up = Up::of(c, (hm, vm), self.scale, dw);
                Plane { p, stride: *stride, up, h: (c.h * c.k, hm * out), v: (c.v * c.k, vm * out), dw, dh }
            })
            .collect();
        let rgb = self.rgb();
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let s = |i: usize| planes[i].get(x, y) as f32;
                let (r, g, b) = match self.comps.len() {
                    1 => (s(0), s(0), s(0)),
                    _ if rgb => (s(0), s(1), s(2)),
                    _ => {
                        let (yy, cb, cr) = (s(0), s(1) - 128.0, s(2) - 128.0);
                        (yy + 1.402 * cr, yy - 0.344_136 * cb - 0.714_136 * cr, yy + 1.772 * cb)
                    }
                };
                px.extend([r, g, b].map(|v| v.round().clamp(0.0, 255.0) as u8));
                px.push(255);
            }
        }
        Ok(Rgba { w, h, px })
    }

    /// One component's samples (`k` by `k` per block) and their row length.
    fn samples(&self, c: &Comp) -> (Vec<u8>, usize) {
        let q = &self.quant[c.q];
        if c.per == 1 {
            // The DC alone: the 1x1 IDCT (what `idct` gives for k = 1, without the other 63 coefficients).
            let v = c.coef.iter().map(|&dc| level(dc as f32 * q[0] as f32 / 8.0)).collect();
            return (v, c.bw);
        }
        let k = c.k;
        let a = basis(k);
        let stride = c.bw * k;
        let mut out = vec![0u8; stride * c.bh * k];
        for by in 0..c.bh {
            for bx in 0..c.bw {
                let at = (by * c.bw + bx) * 64;
                let px = idct(&c.coef[at..at + 64], q, &a);
                for (r, row) in px[..k * k].chunks(k).enumerate() {
                    let o = (by * k + r) * stride + bx * k;
                    out[o..o + k].copy_from_slice(row);
                }
            }
        }
        (out, stride)
    }
}

/// How a component's samples become output pixels: libjpeg-turbo's defaults (jdsample.c, as `_jinit_upsampler`
/// picks them): fancy (triangle) upsampling for 2:1 across (wider than 2 samples), 2:1 down, and both, each sample
/// repeated otherwise and always at an eighth (libjpeg does no fancy upsampling at a scale of 1/8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Up {
    Plain,
    H2V1,
    H1V2,
    H2V2,
}

impl Up {
    fn of(c: &Comp, (hm, vm): (usize, usize), s: Scale, dw: usize) -> Up {
        if s == Scale::Eighth {
            return Up::Plain;
        }
        match (c.h * 2 == hm, c.h == hm, c.v * 2 == vm, c.v == vm) {
            (true, _, _, true) if dw > 2 => Up::H2V1,
            (_, true, true, _) => Up::H1V2,
            (true, _, true, _) if dw > 2 => Up::H2V2,
            _ => Up::Plain,
        }
    }
}

/// One component's samples as the output reads them.
struct Plane<'p> {
    p: &'p [u8],
    stride: usize,
    up: Up,
    /// Samples per output pixels, across and down (plain upsampling).
    h: (usize, usize),
    v: (usize, usize),
    /// The real samples across and down (libjpeg's downsampled size): fancy upsampling repeats the edge beyond.
    dw: usize,
    dh: usize,
}

impl Plane<'_> {
    fn at(&self, i: usize, j: usize) -> i32 {
        self.p[j.min(self.dh - 1) * self.stride + i.min(self.dw - 1)] as i32
    }

    /// The output pixel (x, y): jdsample.c's arithmetic, its rounding biases alternating as there.
    fn get(&self, x: usize, y: usize) -> u8 {
        let near = |n: usize, odd: bool| if odd { n + 1 } else { n.saturating_sub(1) };
        let v = match self.up {
            Up::Plain => return self.p[(y * self.v.0 / self.v.1) * self.stride + x * self.h.0 / self.h.1],
            Up::H2V1 => {
                let (i, odd) = (x / 2, x % 2 == 1);
                (3 * self.at(i, y) + self.at(near(i, odd), y) + if odd { 2 } else { 1 }) >> 2
            }
            Up::H1V2 => {
                let (j, odd) = (y / 2, y % 2 == 1);
                (3 * self.at(x, j) + self.at(x, near(j, odd)) + if odd { 2 } else { 1 }) >> 2
            }
            Up::H2V2 => {
                let (i, j) = (x / 2, y / 2);
                let jn = near(j, y % 2 == 1);
                let col = |i: usize| 3 * self.at(i, j) + self.at(i, jn);
                let odd = x % 2 == 1;
                (3 * col(i) + col(near(i, odd)) + if odd { 7 } else { 8 }) >> 4
            }
        };
        v as u8
    }
}

/// A sample level-shifted to 0..=255.
fn level(s: f32) -> u8 {
    (s + 128.0).round().clamp(0.0, 255.0) as u8
}

/// The 1-D inverse DCT's basis for `k` outputs: row i is the mean of the 8-point basis (T.81 A.3.3) over the
/// pixels i covers, so `k` = 8 is the plain IDCT and a smaller `k` the 8-point one averaged into k samples, which
/// is what libjpeg's scaled IDCTs compute (jidctred.c: the 2x2 keeps the DC and the odd terms).
fn basis(k: usize) -> Vec<[f32; 8]> {
    let n = 8 / k;
    (0..k)
        .map(|i| {
            let mut row = [0f32; 8];
            for (u, r) in row.iter_mut().enumerate() {
                let cu = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                let sum: f32 = (i * n..(i + 1) * n).map(|x| ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0).cos()).sum();
                *r = cu / 2.0 * sum / n as f32;
            }
            row
        })
        .collect()
}

/// The inverse DCT of one block (dequantised by `q`) into `a.len()` by `a.len()` samples (separable), the first
/// k * k of the result, level-shifted to 0..=255.
fn idct(coef: &[i16], q: &[u16; 64], a: &[[f32; 8]]) -> [u8; 64] {
    let k = a.len();
    let mut f = [0f32; 64];
    for (o, (&c, &q)) in f.iter_mut().zip(coef.iter().zip(q)) {
        *o = c as f32 * q as f32;
    }
    let mut rows = [0f32; 64];
    for v in 0..8 {
        for x in 0..k {
            rows[v * k + x] = (0..8).map(|u| a[x][u] * f[v * 8 + u]).sum();
        }
    }
    let mut out = [0u8; 64];
    for x in 0..k {
        for y in 0..k {
            let s: f32 = (0..8).map(|v| a[y][v] * rows[v * k + x]).sum();
            out[y * k + x] = level(s);
        }
    }
    out
}

#[cfg(test)]
#[path = "icon_jpeg_tests.rs"]
pub(crate) mod tests;
