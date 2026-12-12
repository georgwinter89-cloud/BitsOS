//! The entropy-coded part of a JPEG (ITU T.81 annex F and G, Huffman only): the bit reader over a scan's bytes
//! (0xFF00 stuffing, a marker ends the data, restart markers between intervals), the Huffman tables, and one
//! block's coefficients for each kind of scan: sequential, and the four progressive ones (DC first and refine, AC
//! first and refine, as libjpeg's jdphuff.c decodes them). A broken stream is refused with a reason, never a panic.

/// The zigzag order: the natural (row-major) index of the coefficient at zigzag position k.
pub const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47,
    55, 62, 63,
];

/// Codes up to this many bits are found in one look.
const FAST: u32 = 9;

/// A Huffman table (DHT): a lookup for short codes, the canonical ranges for the longer ones.
#[derive(Clone, Debug)]
pub struct Huff {
    /// By the next `FAST` bits: (code length, value); length 0: a longer code.
    fast: Vec<(u8, u8)>,
    /// Per length 1..=16: the largest code of that length (-1: none), and where its values start.
    max: [i32; 17],
    first: [i32; 17],
    at: [usize; 17],
    values: Vec<u8>,
}

impl Huff {
    /// From DHT's 16 counts and the values in code order.
    pub fn new(counts: &[u8; 16], values: Vec<u8>) -> Result<Huff, String> {
        if counts.iter().map(|&c| c as usize).sum::<usize>() != values.len() {
            return Err("eine Huffman-Tabelle passt nicht zu ihren Werten".into());
        }
        let mut h = Huff { fast: vec![(0, 0); 1 << FAST], max: [-1; 17], first: [0; 17], at: [0; 17], values };
        let (mut code, mut k) = (0i32, 0usize);
        for len in 1..=16 {
            let n = counts[len - 1] as usize;
            h.at[len] = k;
            h.first[len] = code;
            for _ in 0..n {
                // As jdhuff.c: a length's codes end below its all-ones code (and stay inside `fast`).
                if code >= (1 << len) - 1 {
                    return Err("eine Huffman-Tabelle hat zu viele Codes".into());
                }
                if len as u32 <= FAST {
                    let shift = FAST - len as u32;
                    for low in 0..(1 << shift) {
                        h.fast[((code as usize) << shift) | low] = (len as u8, h.values[k]);
                    }
                }
                code += 1;
                k += 1;
            }
            if n > 0 {
                h.max[len] = code - 1;
            }
            code <<= 1;
        }
        Ok(h)
    }
}

/// The bits of one scan, most significant first.
pub struct Bits<'a> {
    data: &'a [u8],
    pub pos: usize,
    acc: u64,
    n: u32,
    /// A marker ends the scan's data: zeros follow (as libjpeg pads), `pos` stays on it.
    pub marker: bool,
    /// The file ended inside the scan.
    pub cut: bool,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8], pos: usize) -> Bits<'a> {
        Bits { data, pos, acc: 0, n: 0, marker: false, cut: false }
    }

    fn fill(&mut self) {
        while self.n <= 56 {
            let byte = if self.marker {
                0
            } else if self.pos >= self.data.len() {
                self.cut = true;
                self.marker = true;
                0
            } else if self.data[self.pos] == 0xFF {
                match self.data.get(self.pos + 1) {
                    Some(0) => {
                        self.pos += 2;
                        0xFF
                    }
                    Some(_) => {
                        self.marker = true;
                        0
                    }
                    None => {
                        self.cut = true;
                        self.marker = true;
                        0
                    }
                }
            } else {
                self.pos += 1;
                self.data[self.pos - 1]
            };
            self.acc |= (byte as u64) << (56 - self.n);
            self.n += 8;
        }
    }

    fn peek(&mut self, k: u32) -> u32 {
        if self.n < k {
            self.fill();
        }
        (self.acc >> (64 - k)) as u32
    }

    fn skip(&mut self, k: u32) {
        self.acc <<= k;
        self.n -= k;
    }

    pub fn bits(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        let v = self.peek(k);
        self.skip(k);
        v
    }

    pub fn bit(&mut self) -> bool {
        self.bits(1) == 1
    }

    /// `k` bits as a signed value (T.81 F.2.2.1, EXTEND).
    pub fn signed(&mut self, k: u32) -> i32 {
        if k == 0 {
            return 0;
        }
        let v = self.bits(k) as i32;
        if v < 1 << (k - 1) { v - (1 << k) + 1 } else { v }
    }

    pub fn decode(&mut self, h: &Huff) -> Result<u8, String> {
        let look = self.peek(FAST) as usize;
        let (len, v) = h.fast[look];
        if len > 0 {
            self.skip(len as u32);
            return Ok(v);
        }
        for len in FAST as usize + 1..=16 {
            let code = self.peek(len as u32) as i32;
            if code <= h.max[len] {
                self.skip(len as u32);
                return h.values.get(h.at[len] + (code - h.first[len]) as usize).copied().ok_or_else(|| "ein Huffman-Code ohne Wert".to_string());
            }
        }
        Err("ein Huffman-Code, den keine Tabelle kennt".into())
    }

    /// The restart marker between two intervals: the bits left go, the marker is passed.
    pub fn restart(&mut self) -> Result<(), String> {
        self.acc = 0;
        self.n = 0;
        if !self.marker {
            // The interval's bits ended before the marker (padding ones): it follows them.
            self.pos = next_marker(self.data, self.pos);
        }
        match self.data.get(self.pos..self.pos + 2) {
            Some([0xFF, m]) if (0xD0..=0xD7).contains(m) => {
                self.pos += 2;
                self.marker = false;
                Ok(())
            }
            _ => Err("eine Neustartmarke fehlt".into()),
        }
    }
}

/// The next marker at or after `pos` (an 0xFF not followed by the stuffing 0x00), or the end.
pub fn next_marker(data: &[u8], mut pos: usize) -> usize {
    while pos + 1 < data.len() && !(data[pos] == 0xFF && data[pos + 1] != 0) {
        pos += 1;
    }
    if pos + 1 >= data.len() { data.len() } else { pos }
}

/// Where a block's coefficients go: all 64 (natural order), or the DC alone (an eighth's decode).
pub enum Dest<'b> {
    All(&'b mut [i16]),
    Dc(&'b mut i16),
}

/// A sequential scan's block: the DC difference, then the AC run lengths (all of them read, so the next block starts
/// right; an eighth's decode keeps the DC alone).
pub fn sequential(b: &mut Bits, dc: &Huff, ac: &Huff, pred: &mut i32, out: Dest) -> Result<(), String> {
    let s = b.decode(dc)? as u32;
    if s > 11 {
        return Err("ein DC-Wert außerhalb von 8 Bit".into());
    }
    // A hostile file's differences may run past i32: they wrap, as libjpeg-turbo adds them unsigned.
    *pred = pred.wrapping_add(b.signed(s));
    let mut k = 1;
    match out {
        Dest::Dc(d) => {
            *d = *pred as i16;
            while k < 64 {
                let rs = b.decode(ac)?;
                let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
                if s == 0 {
                    if r != 15 {
                        break;
                    }
                    k += 16;
                } else {
                    k += r;
                    b.bits(s);
                    k += 1;
                }
            }
        }
        Dest::All(blk) => {
            blk[0] = *pred as i16;
            while k < 64 {
                let rs = b.decode(ac)?;
                let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
                if s == 0 {
                    if r != 15 {
                        break;
                    }
                    k += 16;
                } else {
                    k += r;
                    let at = *ZIGZAG.get(k).ok_or("eine AC-Folge über den Block hinaus")?;
                    blk[at] = b.signed(s) as i16;
                    k += 1;
                }
            }
        }
    }
    if k > 64 {
        return Err("eine AC-Folge über den Block hinaus".into());
    }
    Ok(())
}

/// A progressive DC scan's block: the first (its difference, shifted by `al`) or a refinement (one more bit).
pub fn dc_progressive(b: &mut Bits, dc: Option<&Huff>, pred: &mut i32, ah: u8, al: u8, out: &mut i16) -> Result<(), String> {
    if ah == 0 {
        let s = b.decode(dc.ok_or("ein DC-Scan ohne Tabelle")?)? as u32;
        if s > 11 {
            return Err("ein DC-Wert außerhalb von 8 Bit".into());
        }
        *pred = pred.wrapping_add(b.signed(s));
        *out = (*pred << al) as i16;
    } else if b.bit() {
        *out |= 1 << al;
    }
    Ok(())
}

/// A progressive AC scan's block of the band `ss..=se`: the first pass (with its runs of empty blocks, `eob`) or a
/// refinement (one more bit of every coefficient already there, the new ones ±1 << al), as jdphuff.c.
pub fn ac_progressive(b: &mut Bits, ac: &Huff, (ss, se): (usize, usize), (ah, al): (u8, u8), eob: &mut u32, blk: &mut [i16]) -> Result<(), String> {
    if se > 63 || ss > se {
        return Err("ein AC-Band außerhalb des Blocks".into());
    }
    if ah == 0 {
        if *eob > 0 {
            *eob -= 1;
            return Ok(());
        }
        let mut k = ss;
        while k <= se {
            let rs = b.decode(ac)?;
            let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
            if s == 0 {
                if r < 15 {
                    *eob = (1 << r) - 1 + b.bits(r as u32);
                    break;
                }
                k += 16;
            } else {
                k += r;
                let at = *ZIGZAG.get(k).ok_or("eine AC-Folge über den Block hinaus")?;
                blk[at] = (b.signed(s) * (1 << al)) as i16;
                k += 1;
            }
        }
        return Ok(());
    }
    let (p1, m1) = (1i16 << al, -1i16 << al);
    // A coefficient wraps as libjpeg's JCOEF (a short) does when a damaged file refines it past its range.
    let refine = |b: &mut Bits, c: &mut i16| {
        if b.bit() && (*c & p1) == 0 {
            *c = c.wrapping_add(if *c >= 0 { p1 } else { m1 });
        }
    };
    let mut k = ss;
    if *eob == 0 {
        while k <= se {
            let rs = b.decode(ac)?;
            let (mut r, s) = ((rs >> 4) as i32, rs & 15);
            let mut new = 0i16;
            if s != 0 {
                new = if b.bit() { p1 } else { m1 };
            } else if r != 15 {
                *eob = (1 << r) + b.bits(r as u32);
                break;
            }
            while k <= se {
                let c = &mut blk[ZIGZAG[k]];
                if *c != 0 {
                    refine(b, c);
                } else {
                    if r == 0 {
                        break;
                    }
                    r -= 1;
                }
                k += 1;
            }
            if new != 0 {
                let at = *ZIGZAG.get(k).ok_or("eine AC-Folge über den Block hinaus")?;
                blk[at] = new;
            }
            k += 1;
        }
    }
    if *eob > 0 {
        while k <= se {
            let c = &mut blk[ZIGZAG[k]];
            if *c != 0 {
                refine(b, c);
            }
            k += 1;
        }
        *eob -= 1;
    }
    Ok(())
}
