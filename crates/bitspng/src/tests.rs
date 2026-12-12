//! The writer's round trips, the reader's refusals (a PNG the boot screen reads is input) and the still picture's
//! rule.
extern crate std;

use crate::decode::{SIGNATURE, decode_rgb, parse};
use crate::encode::{BATCH, PngError, crc32, encode_rgb, encode_rgb_text, xrgb_to_rgb};
use crate::still;
use alloc::vec;
use alloc::vec::Vec;

fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
    decode_rgb(png).expect("a valid PNG")
}


fn picture(w: u32, h: u32) -> Vec<u32> {
    let mut seed = 0x1234_5678u32;
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if (x / 7 + y / 5) % 3 == 0 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                seed >> 8
            } else {
                0x0010_1418 + (y / 16) * 0x10
            }
        })
        .collect()
}

/// The CRC-32 is PNG's (ISO-HDLC) on known texts.
#[test]
fn crc_of_known_text() {
    assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
    assert_eq!(crc32(&[b"IEND"]), 0xAE42_6082);
}

/// Every pixel written comes back exactly, at several sizes.
#[test]
fn round_trip_exact_pixels() {
    for (w, h) in [(1, 1), (2, 3), (17, 9), (640, 33), (300, 400)] {
        let px = picture(w, h);
        let png = encode_rgb(w, h, usize::MAX, |y, buf| xrgb_to_rgb(&px[(y * w) as usize..((y + 1) * w) as usize], buf)).unwrap();
        let (dw, dh, rgb) = decode(&png);
        assert_eq!((dw, dh), (w, h));
        for (i, p) in px.iter().enumerate() {
            assert_eq!([rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]], [(p >> 16) as u8, (p >> 8) as u8, *p as u8], "{w}x{h} pixel {i}");
        }
    }
}

/// A picture past the limit stops early, and impossible sizes or broken files are errors, not panics.
#[test]
fn too_big_stops_early_and_bad_sizes_are_errors() {
    let (w, h) = (512, 512);
    let mut seed = 7u32;
    let noise: Vec<u32> = (0..w * h).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); seed }).collect();
    let r = encode_rgb(w, h, 64 * 1024, |y, buf| xrgb_to_rgb(&noise[(y * w) as usize..((y + 1) * w) as usize], buf));
    match r {
        Err(PngError::TooBig { rows, bytes }) => assert!(rows < h && bytes <= 64 * 1024 + 2 * BATCH, "{rows} {bytes}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(encode_rgb(0, 5, usize::MAX, |_, _| {}), Err(PngError::BadSize));
    assert_eq!(encode_rgb(5, 0, usize::MAX, |_, _| {}), Err(PngError::BadSize));
    assert_eq!(encode_rgb(u32::MAX, 1, usize::MAX, |_, _| {}), Err(PngError::BadSize));
    let png = encode_rgb(3, 2, usize::MAX, |_, b| b.fill(7)).unwrap();
    assert!(decode_rgb(&png[..png.len() - 1]).is_err() && decode_rgb(b"nope").is_err());
    let mut broken = png.clone();
    broken[40] ^= 1;
    assert!(decode_rgb(&broken).is_err());
}

/// A 2560x1440 console-like picture round trip; the time is only printed (`--nocapture`), it is judged on
/// the Mini-PC (the desk's check list). Runs in the gate's host tests (about 0.1 s).
#[test]
fn png_1440p_timing() {
    let (w, h) = (2560u32, 1440u32);
    let font = include_bytes!("../../display/src/font/cp437-8x16.bin");
    let mut px = vec![0x0010_1418u32; (w * h) as usize];
    let text = b"[    1.234567] mcp http.request peer=10.0.2.2 what=\"POST /mcp\" status=200 bytes=176 ms=3 rpc=tools/call tool=screen";
    for row in 0..(h / 32) {
        for (col, &c) in text.iter().cycle().skip(row as usize * 7).take(150).enumerate() {
            for gy in 0..16u32 {
                let bits = font[c as usize * 16 + gy as usize];
                for gx in 0..8u32 {
                    if bits & (0x80 >> gx) != 0 {
                        for s in 0..4 {
                            let (x, y) = (col as u32 * 16 + gx * 2 + (s & 1), row * 32 + gy * 2 + (s >> 1));
                            px[(y * w + x) as usize] = if row % 5 == 0 { 0x00FF_C040 } else { 0x00C8_C8C8 };
                        }
                    }
                }
            }
        }
    }
    let t = std::time::Instant::now();
    let png = encode_rgb(w, h, usize::MAX, |y, buf| xrgb_to_rgb(&px[(y * w) as usize..((y + 1) * w) as usize], buf)).unwrap();
    std::println!("1440p console picture: {} bytes in {:?}", png.len(), t.elapsed());
    let (_, _, rgb) = decode(&png);
    assert_eq!(rgb.len(), (w * h * 3) as usize);
}

/// A small PNG with the given chunks after the signature (each with its right CRC).
fn chunks(list: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    for (ty, data) in list {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(*ty);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32(&[*ty, data]).to_be_bytes());
    }
    out
}

fn ihdr(w: u32, h: u32, depth: u8, colour: u8, interlace: u8) -> Vec<u8> {
    let mut d = w.to_be_bytes().to_vec();
    d.extend_from_slice(&h.to_be_bytes());
    d.extend_from_slice(&[depth, colour, 0, 0, interlace]);
    d
}

fn zlib(raw: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(raw, 6)
}

fn refused(png: &[u8]) -> &'static str {
    match parse(png).and_then(|p| p.rgb().map(|_| ())) {
        Ok(()) => panic!("taken"),
        Err(e) => e,
    }
}

/// Every way a file is no PNG the reader takes is refused with its own plain reason, never a panic; a header's
/// size is never allocated before the data proves it (a huge header with little data allocates nothing big).
#[test]
fn the_reader_refuses_each_wrong_file_with_its_reason() {
    let good = encode_rgb(4, 3, usize::MAX, |y, b| b.fill(y as u8)).unwrap();
    assert_eq!(decode(&good), (4, 3, [vec![0u8; 12], vec![1; 12], vec![2; 12]].concat()));
    let idat = zlib(&[0u8; 3 * 13]);
    let end: (&[u8; 4], &[u8]) = (b"IEND", &[]);
    assert_eq!(refused(b"GIF89a"), "no PNG signature");
    assert_eq!(refused(&good[..good.len() - 1]), "cut off");
    let mut broken = good.clone();
    broken[20] ^= 1;
    assert_eq!(refused(&broken), "bad chunk CRC");
    let mut more = good.clone();
    more.push(0);
    assert_eq!(refused(&more), "data after the end chunk");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 16, 2, 0)), (b"IDAT", &idat), end])), "not 8 bits per channel");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 3, 0)), (b"IDAT", &idat), end])), "not RGB without alpha (colour type 2)");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 6, 0)), (b"IDAT", &idat), end])), "not RGB without alpha (colour type 2)");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 1)), (b"IDAT", &idat), end])), "interlaced");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(0, 3, 8, 2, 0)), (b"IDAT", &idat), end])), "no size or a side above 32768");
    assert_eq!(refused(&chunks(&[(b"IDAT", &idat), (b"IHDR", &ihdr(4, 3, 8, 2, 0)), end])), "the header is not the first chunk");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"PLTE", &[0; 3]), (b"IDAT", &idat), end])), "a chunk other than IHDR, tEXt, IDAT and IEND");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), end])), "no picture data");
    let split = chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"IDAT", &idat[..5]), (b"tEXt", b"k\0v"), (b"IDAT", &idat[5..]), end]);
    assert_eq!(refused(&split), "the picture data is not in one run of chunks");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"IDAT", &idat), (b"IEND", b"x")])), "the end chunk has data");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"IDAT", b"no zlib"), end])), "bad zlib stream");
    // 13 bytes per row for a 4 x 3 picture: one row short, one row too many, a bad filter byte.
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"IDAT", &zlib(&[0u8; 26])), end])), "less picture data than the header's size");
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"IDAT", &zlib(&[0u8; 52])), end])), "more picture data than the header's size");
    let mut bad_filter = vec![0u8; 39];
    bad_filter[13] = 9;
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"IDAT", &zlib(&bad_filter)), end])), "an unknown row filter");
    let mut adler = zlib(&[0u8; 39]);
    let n = adler.len();
    adler[n - 1] ^= 1;
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(4, 3, 8, 2, 0)), (b"IDAT", &adler), end])), "bad zlib checksum");
    // 32768 x 32768 x 3 is 3 GiB: refused by the size of its data before any buffer is asked for.
    let huge = refused(&chunks(&[(b"IHDR", &ihdr(32768, 32768, 8, 2, 0)), (b"IDAT", &idat), end]));
    assert_eq!(huge, crate::decode::TOO_BIG);
    assert_eq!(refused(&chunks(&[(b"IHDR", &ihdr(32769, 1, 8, 2, 0)), (b"IDAT", &idat), end])), "no size or a side above 32768");
}

/// All five row filters are undone (the writer uses only Sub and Up).
#[test]
fn every_row_filter_is_undone() {
    let px: [[u8; 6]; 2] = [[10, 20, 30, 40, 50, 60], [15, 25, 35, 45, 55, 65]];
    for f in 0..=4u8 {
        let mut raw = Vec::new();
        for (y, row) in px.iter().enumerate() {
            raw.push(f);
            for x in 0..6 {
                let a = if x >= 3 { row[x - 3] as i16 } else { 0 };
                let b = if y > 0 { px[y - 1][x] as i16 } else { 0 };
                let c = if x >= 3 && y > 0 { px[y - 1][x - 3] as i16 } else { 0 };
                let pred = match f {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => (a + b) / 2,
                    _ => {
                        let p = a + b - c;
                        let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                        if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
                    }
                };
                raw.push(row[x].wrapping_sub(pred as u8));
            }
        }
        let png = chunks(&[(b"IHDR", &ihdr(2, 2, 8, 2, 0)), (b"IDAT", &zlib(&raw)), (b"IEND", &[])]);
        assert_eq!(decode(&png).2, px.concat(), "filter {f}");
    }
}

/// The text chunks the writer puts after the header are read back by keyword.
#[test]
fn text_chunks_round_trip() {
    let png = encode_rgb_text(2, 1, usize::MAX, &[("one", "a b"), ("two", "c")], |_, b| b.fill(3)).unwrap();
    let p = parse(&png).unwrap();
    assert_eq!((p.text("one"), p.text("two"), p.text("three")), (Some("a b"), Some("c"), None));
    assert_eq!(p.rgb().unwrap(), vec![3u8; 6]);
}

fn still_png(w: u32, h: u32, text: &str) -> Vec<u8> {
    encode_rgb_text(w, h, usize::MAX, &[(still::KEY, text)], |_, b| b.fill(9)).unwrap()
}

/// AS-4: the still picture's rule, as the build and the kernel check it: its size, its text, its set.
#[test]
fn a_still_picture_is_its_sets_at_2560x1440_with_its_facts() {
    let text = still::text("absicht", true, "00ff");
    assert_eq!(text, "v1 set=absicht list=1 stamp=00ff");
    let good = still_png(2560, 1440, &text);
    let (p, f) = still::check(&good, "absicht").unwrap();
    assert_eq!((f.set, f.list, f.stamp), ("absicht", true, "00ff"));
    assert_eq!(p.rgb().unwrap().len(), 2560 * 1440 * 3);
    assert_eq!(still::check(&good, "licht").unwrap_err(), "the picture of another set");
    assert_eq!(still::check(&still_png(1920, 1080, &text), "absicht").unwrap_err(), "not 2560x1440");
    assert_eq!(still::check(&still_png(2560, 1440, "v2 set=absicht list=1 stamp=0"), "absicht").unwrap_err(), "no bitsos-still text of format v1");
    assert_eq!(still::check(&still_png(2560, 1440, "v1 set=absicht list=2 stamp=0"), "absicht").unwrap_err(), "no bitsos-still text of format v1");
    assert_eq!(still::check(&encode_rgb(2560, 1440, usize::MAX, |_, b| b.fill(1)).unwrap(), "absicht").unwrap_err(), "no bitsos-still text of format v1");
    let mut big = good.clone();
    big.resize(still::MOST_BYTES + 1, 0);
    assert_eq!(still::check(&big, "absicht").unwrap_err(), "larger than 12 MiB");
    assert!(still::check(b"\x89PNG", "absicht").is_err());
}
