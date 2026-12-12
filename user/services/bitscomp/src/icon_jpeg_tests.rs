//! Wave 63: the JPEG reader against libjpeg-turbo's own decodes of the same files (tools/jpeg_corpus.py: whole with
//! the reader's method and with djpeg's defaults, and djpeg's 1/8 decode), every kind it reads; what it refuses,
//! with its reason; mutated files never make it panic.

use super::*;

#[path = "icon_jpeg_corpus.rs"]
pub(crate) mod corpus;

/// The most a whole decode was measured off djpeg's defaults: the float IDCT against libjpeg's integer one.
const DEFAULTS_OFF: u8 = 2;
/// The most a whole decode was measured off djpeg with the reader's own method (`-dct float`): rounding alone.
const METHOD_OFF: u8 = 1;
/// The most an eighth was measured off djpeg's 1/8 decode: the averaged 8-point basis against jidctred.c's formulas.
const EIGHTH_OFF: u8 = 1;

pub(crate) fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

/// The largest difference of one channel between our RGBA and the reference's RGB.
fn worst(img: &Rgba, rgb: &[u8]) -> u8 {
    assert_eq!(img.px.len() / 4, rgb.len() / 3);
    img.px.chunks(4).zip(rgb.chunks(3)).flat_map(|(a, b)| (0..3).map(move |k| a[k].abs_diff(b[k]))).max().unwrap()
}

/// Baseline (4:2:0, 4:4:4, 4:2:2, 4:4:0, 4:1:1, grey, and mixed factors that give one component libjpeg's 4x4
/// scaled IDCT at an eighth), restart markers, progressive (colour and grey, with successive approximation) and RGB
/// (by Adobe's flag, by the ids, and a JFIF marker that makes it YCbCr) decode as libjpeg-turbo decodes them, whole
/// and at an eighth (the colour of 4:2:0 too, by libjpeg's 2x2 IDCT, and the 4x4 one); the header gives the size
/// first. Whole, it upsamples as djpeg's defaults do (fancy); against them, with their integer IDCT,
/// it is off by no more than measured (tools/jpeg_corpus.py, libjpeg-turbo 3.2.1): the module's declared difference
#[test]
fn every_kind_matches_libjpegs_decode() {
    for c in corpus::CASES {
        let jpeg = bytes(c.jpeg);
        let h = header(&jpeg).unwrap_or_else(|e| panic!("{}: {e}", c.name));
        assert_eq!((h.w, h.h), c.size, "{}", c.name);
        assert_eq!(h.progressive, c.name.starts_with("progressive"), "{}", c.name);
        let full = decode(&jpeg, Scale::Full).unwrap_or_else(|e| panic!("{}: {e}", c.name));
        assert_eq!((full.w, full.h), c.size, "{}", c.name);
        let d = worst(&full, &bytes(c.full));
        assert!(d <= METHOD_OFF, "{}: whole, off by {d}", c.name);
        let d = worst(&full, &bytes(c.full_default));
        assert!(d <= DEFAULTS_OFF, "{}: whole against djpeg's defaults, off by {d}", c.name);
        let eighth = decode(&jpeg, Scale::Eighth).unwrap_or_else(|e| panic!("{}: {e}", c.name));
        assert_eq!((eighth.w, eighth.h), c.eighth_size, "{}", c.name);
        assert_eq!(h.size_at(Scale::Eighth), c.eighth_size, "{}", c.name);
        let d = worst(&eighth, &bytes(c.eighth));
        assert!(d <= EIGHTH_OFF, "{}: an eighth, off by {d}", c.name);
        let d = decoded(&jpeg, Scale::Eighth).unwrap();
        // The brightness is the first component's samples where it is Y (not R).
        if d.rgb() {
            continue;
        }
        // Where Y is not the finest component (sample_4x4_idct), djpeg repeats its samples to the output's size.
        let c0 = &d.comps[0];
        let (y, stride) = d.samples(c0);
        let (hm, vm) = h.max_sampling();
        let (fx, fy) = (c0.h * c0.k, c0.v * c0.k);
        let luma = bytes(c.eighth_luma);
        let w = c.eighth_size.0 as usize;
        let at = |i: usize| (i / w * fy / vm as usize) * stride + i % w * fx / hm as usize;
        let off = luma.iter().enumerate().map(|(i, &l)| y[at(i)].abs_diff(l)).max().unwrap();
        assert!(off <= 1, "{}: the brightness of an eighth, off by {off}", c.name);
    }
    let odd = bytes(corpus::CASES.iter().find(|c| c.name == "sample_4x4_idct").unwrap().jpeg);
    assert!(decoded(&odd, Scale::Eighth).unwrap().comps.iter().any(|c| c.k == 4), "the case gives a component the 4x4 IDCT");
    let rst = bytes(corpus::CASES.iter().find(|c| c.name == "restarts").unwrap().jpeg);
    assert!(rst.windows(2).filter(|w| w[0] == 0xFF && (0xD0..=0xD7).contains(&w[1])).count() > 3, "the case has restart markers");
}

/// The memory a decode asks follows from the header alone: an eighth needs a small part of the whole. Where every
/// component keeps its DC alone (4:4:4) that is under a tenth; the colour of 4:2:0 keeps its coefficients whole for
/// libjpeg's 2x2 IDCT, so a 4032x3024 photo's eighth needs about 14 MB, still under a sixth of the whole
#[test]
fn the_memory_follows_from_the_header() {
    let case = |name: &str| header(&bytes(corpus::CASES.iter().find(|c| c.name == name).unwrap().jpeg)).unwrap();
    let h = case("baseline_444");
    assert!(need(&h, Scale::Eighth) * 10 < need(&h, Scale::Full));
    let h = case("baseline_420");
    assert!(need(&h, Scale::Eighth) * 5 < need(&h, Scale::Full));
    let photo = Header { w: 4032, h: 3024, progressive: false, sampling: vec![(2, 2), (1, 1), (1, 1)] };
    let full = need(&photo, Scale::Full);
    let eighth = need(&photo, Scale::Eighth);
    assert!(full > 4032 * 3024 * 4, "the whole output alone is 48 MB: {full}");
    assert!(eighth < 16 << 20 && eighth * 6 < full, "{eighth} of {full}");
}

/// A cut file, a file that is no JPEG, a CMYK or 12 bit one, arithmetic coding, a header without a size and a
/// broken Huffman stream are refused with a reason (never a panic)
#[test]
fn broken_and_foreign_files_are_refused() {
    let good = bytes(corpus::CASES[0].jpeg);
    let half = &good[..good.len() / 2];
    assert!(decode(half, Scale::Full).unwrap_err().contains("abgeschnitten"));
    assert!(decode(half, Scale::Eighth).is_err());
    assert_eq!(header(b"\x89PNG\r\n\x1a\n").unwrap_err(), "kein JPEG");
    let sof = good.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    let with = |at: usize, v: u8| {
        let mut b = good.clone();
        b[at] = v;
        b
    };
    assert!(header(&with(sof + 4, 12)).unwrap_err().contains("8 Bit"), "12 bits");
    assert!(header(&with(sof + 9, 4)).is_err(), "four channels");
    assert!(header(&with(sof + 1, 0xC9)).unwrap_err().contains("arithmetisch"));
    let mut no_size = good.clone();
    no_size[sof + 5..sof + 7].copy_from_slice(&[0, 0]);
    assert!(header(&no_size).unwrap_err().contains("ohne Größe"));
    // The entropy data overwritten with a code no table has.
    let sos = good.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    let len = u16::from_be_bytes([good[sos + 2], good[sos + 3]]) as usize;
    let mut junk = good.clone();
    for b in &mut junk[sos + 2 + len..sos + 2 + len + 40] {
        *b = 0xFE;
    }
    assert!(decode(&junk, Scale::Full).is_err());
    for n in 0..good.len() {
        // Every prefix: an answer, never a panic.
        let _ = decode(&good[..n], Scale::Full);
    }
}



/// The reader takes files from any folder, sticks too, and a panic would end the whole file view (panic = abort)
/// and again on each reopening of that folder. Mutated copies of every corpus file (cut at every length; random
/// bytes changed; other sizes and sampling in the frame header) give a picture of the header's size or a reason,
/// never a panic. Each goes the thumbnail's way: its header's memory need is weighed
/// first (here against 1 MB, which keeps the test short) and only then is it decoded, whole and at an eighth
#[test]
fn mutated_files_never_panic() {
    let check = |name: &str, what: &str, b: &[u8]| {
        for s in [Scale::Full, Scale::Eighth] {
            let Ok(h) = header(b) else { continue };
            if need(&h, s) > 1 << 20 {
                continue;
            }
            let run = std::panic::catch_unwind(|| decode(b, s));
            match run {
                Err(_) => panic!("{name}, {what}, {s:?}: the reader panicked"),
                Ok(Ok(img)) => assert_eq!((img.w, img.h, img.px.len()), (h.size_at(s).0, h.size_at(s).1, img.w as usize * img.h as usize * 4), "{name}, {what}"),
                Ok(Err(why)) => assert!(!why.is_empty(), "{name}, {what}: a refusal names its reason"),
            }
        }
    };
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for c in corpus::CASES {
        let good = bytes(c.jpeg);
        for n in 0..good.len() {
            check(c.name, &format!("cut at {n}"), &good[..n]);
        }
        for m in 0..600 {
            let mut b = good.clone();
            for _ in 0..1 + random() % 4 {
                let at = (random() % b.len() as u64) as usize;
                b[at] = if random() % 4 == 0 { 0xFF } else { random() as u8 };
            }
            check(c.name, &format!("mutant {m}"), &b);
        }
        let sof = good.windows(2).position(|w| w[0] == 0xFF && matches!(w[1], 0xC0..=0xC2)).unwrap();
        for (w, h) in [(1u16, 1u16), (7, 9), (8, 8), (255, 1), (1, 65535), (65535, 65535), (1000, 750)] {
            for sampling in [0x11u8, 0x22, 0x44, 0x41, 0x14, 0x00, 0x55, random() as u8] {
                let mut b = good.clone();
                b[sof + 5..sof + 7].copy_from_slice(&h.to_be_bytes());
                b[sof + 7..sof + 9].copy_from_slice(&w.to_be_bytes());
                b[sof + 11] = sampling;
                check(c.name, &format!("{w}x{h}, sampling {sampling:#04x}"), &b);
            }
        }
    }
}

/// A Huffman table with more codes than its lengths hold, or one that uses a length's all-ones code, is refused as
/// libjpeg refuses it (jdhuff.c), never an index past the lookup; a DC difference past i32 wraps (as libjpeg-turbo
/// adds it unsigned) instead of overflowing
#[test]
fn odd_tables_and_sums_are_no_panic() {
    let counts = |first: u8| {
        let mut c = [0u8; 16];
        c[0] = first;
        c
    };
    assert!(Huff::new(&counts(3), vec![0, 1, 2]).unwrap_err().contains("zu viele Codes"));
    assert!(Huff::new(&counts(2), vec![0, 1]).unwrap_err().contains("zu viele Codes"), "the all-ones code");
    let mut nine = [0u8; 16];
    nine[8] = 255;
    assert!(Huff::new(&nine, (0..=254).collect()).is_ok(), "255 codes of 9 bits fit below the all-ones one");
    // 255 codes of 8 bits leave one 9-bit code below the all-ones one, not two: past the lookup without the check.
    let mut full = [0u8; 16];
    full[7] = 255;
    full[8] = 1;
    assert!(Huff::new(&full, vec![0; 256]).is_ok());
    full[8] = 2;
    assert!(Huff::new(&full, vec![0; 257]).unwrap_err().contains("zu viele Codes"));
    // DC: the 1-bit code 0 is category 11; AC: the 1-bit code 0 ends the block. 0, eleven ones (+2047), 0.
    let (dc, ac) = (Huff::new(&counts(1), vec![11]).unwrap(), Huff::new(&counts(1), vec![0]).unwrap());
    let data = [0x7F, 0xF0, 0xFF, 0xD9];
    let mut bits = Bits::new(&data, 0);
    let (mut pred, mut out) = (i32::MAX, 0i16);
    scan::sequential(&mut bits, &dc, &ac, &mut pred, Dest::Dc(&mut out)).unwrap();
    assert_eq!(pred, i32::MAX.wrapping_add(2047));
}
