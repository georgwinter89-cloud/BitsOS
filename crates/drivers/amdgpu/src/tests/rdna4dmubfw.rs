//! Wave 46 (DU): the DMUB's file, its windows and the VBIOS as Linux reads them (`dmubfw`, `vfct`), pure. The real
//! file's layout (read 20.11. from the host's /lib/firmware by its documented header, nothing copied) gives the
//! trace's offsets exactly; both of Linux's places of the meta and its two tries are held to Linux's arithmetic.

use crate::rdna4::dmubfw::{self, Bad, LayoutBad};
use crate::rdna4::fakefiles::{file, vbios, vfct, vfct_with};
use crate::rdna4::linuxseq::{self, What};
use crate::rdna4::vfct::{self, Ident};
use std::vec::Vec;

/// A DMUB file with the common header, inst const and bss sizes, and a meta block of these sizes at `meta`.
fn fw_file(inst: u32, bss: u32, meta: Option<usize>, sizes: (u32, u32, u32)) -> Vec<u8> {
    let mut b = file(1, 0, 40, (inst + bss) as usize, 0x30, Some(inst), &[(32, inst), (36, bss)]);
    if let Some(at) = meta {
        for (i, w) in [dmubfw::META_MAGIC, sizes.0, sizes.1, 0x0A00_5000, 1, sizes.2].iter().enumerate() {
            b[at + 4 * i..at + 4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
    }
    b
}

/// The real file: header 0x28 bytes, the array at 0x100, inst const 0x59da0, no bss, the meta at 0x59d5c.
fn real() -> Vec<u8> {
    fw_file(0x59da0, 0, Some(0x59d5c), (107_072, 65_552, 1280))
}

#[test]
fn the_real_files_windows_are_linuxs_and_give_the_traces_offsets() {
    let b = real();
    assert_eq!(b.len(), 368_288, "the real file's size");
    let fw = dmubfw::parse(&b).unwrap();
    let meta = fw.meta.unwrap();
    // The meta is found at the instruction part's end less the footer, 4 bytes in (`i` = 4 of Linux's 16).
    assert_eq!((meta.at, meta.fw_region_size, meta.trace_buffer_size, meta.shared_state_size), (0x59d5c, 0x1a240, 0x10010, 0x500));
    // Window 0 is the size after Linux took the PSP header and one footer off: 0x59da0 - 0x100 - 0x100.
    assert_eq!(fw.inst_size, 0x59ba0);
    let l = dmubfw::layout(dmubfw::sizes(&fw, 0xe600)).unwrap();
    assert_eq!(l.base, [0, 0x59c00, 0xf9c00, 0xf9c00, 0x108200, 0x10c200, 0x11c300, 0x136600, 0x136a00, 0x137700, 0x137d00, 0x147d00]);
    assert_eq!((l.fb_size, l.size(3), l.size(4), l.size(5), l.size(6), l.size(9)), (0x14c000, 0xe600, 0x4000, 0x10040, 0x1a240, 0x600));
    // 332 pages, Linux's buffer (init.txt line 280), and every window Linux named lies where these say.
    assert_eq!(l.fb_size / 4096, 332);
    let sec = linuxseq::section("dmub").unwrap();
    let w = |name: &str| sec.lines.iter().find_map(|x| match x.what {
        What::Write { name: n, value, .. } if n == name => Some(u64::from(value)),
        _ => None,
    }).unwrap();
    let at = |lo: &str, hi: &str| w(lo) | w(hi) << 32;
    let base = at("DMCUB_REGION3_CW3_OFFSET", "DMCUB_REGION3_CW3_OFFSET_HIGH") - u64::from(l.base[3]);
    assert_eq!(base, 0x83_da80_0000, "Linux's buffer begins on a page");
    for (lo, w) in [("DMCUB_REGION3_CW4_OFFSET", 4), ("DMCUB_REGION3_CW5_OFFSET", 5), ("DMCUB_REGION5_OFFSET", 5), ("DMCUB_REGION3_CW6_OFFSET", 6), ("DMCUB_REGION6_OFFSET", 9)] {
        assert_eq!(at(lo, &std::format!("{lo}_HIGH")), base + u64::from(l.base[w]), "{lo}");
    }
    // The section's own sizes, as the stage's rules read them.
    assert_eq!(crate::rdna4::dmubstage::window_bytes(&sec), Some([0xe600, 0x4000, 0x10040, 0x1a240, 0x600]));
}

#[test]
fn the_meta_in_the_bss_part_is_linuxs_legacy_place() {
    // Legacy: the meta 0x24 before the end of the bss part, found at the first try.
    let (inst, bss) = (0x2000u32, 0x400u32);
    let at = 0x100 + (inst + bss) as usize - 0x24 - 64;
    let fw = dmubfw::parse(&fw_file(inst, bss, Some(at), (0x2000, 0x1000, 0x700))).unwrap();
    assert_eq!((fw.meta.map(|m| m.at), fw.inst_size, fw.bss.len()), (Some(at), inst - 0x200, 0x400));
    let l = dmubfw::layout(dmubfw::sizes(&fw, 0x1000)).unwrap();
    assert_eq!((l.size(dmubfw::BSS), l.size(dmubfw::FW_STATE), l.size(dmubfw::TRACE), l.size(dmubfw::SHARED_STATE)), (0x400, 0x2000, 0x1000, 0x700));
    // With a bss part Linux looks nowhere else: a meta in the instruction part is not seen.
    let fw = dmubfw::parse(&fw_file(inst, bss, Some(0x100 + inst as usize - 0x100 - 64), (0x2000, 0x1000, 0x700))).unwrap();
    assert_eq!(fw.meta, None);
}

#[test]
fn the_second_try_takes_a_second_footer_off_and_without_a_meta_linux_goes_on_with_its_defaults() {
    let inst = 0x2000u32;
    // At the end of the instruction part less two footers: found only on the second try, which keeps the size.
    let blob = 0x100 + 0x100;
    let twice = (inst - 0x300) as usize;
    let fw = dmubfw::parse(&fw_file(inst, 0, Some(blob + twice - 64), (0x3000, 0x2000, 0x100))).unwrap();
    assert_eq!((fw.meta.map(|m| m.at), fw.inst_size), (Some(blob + twice - 64), inst - 0x300));
    // The first try's 16 places: offsets 0 to 15 from the end.
    let once = (inst - 0x200) as usize;
    for i in [0usize, 15] {
        let fw = dmubfw::parse(&fw_file(inst, 0, Some(blob + once - i - 64), (0x3000, 0x2000, 0x100))).unwrap();
        assert_eq!((fw.meta.map(|m| m.at), fw.inst_size), (Some(blob + once - i - 64), inst - 0x200), "{i}");
    }
    // None at all: one footer off, Linux's 64 KiB for the state and the trace, the shared state's minimum.
    let fw = dmubfw::parse(&fw_file(inst, 0, None, (0, 0, 0))).unwrap();
    assert_eq!((fw.meta, fw.inst_size), (None, inst - 0x200));
    let s = dmubfw::sizes(&fw, 0xe600);
    assert_eq!((s[dmubfw::FW_STATE], s[dmubfw::TRACE], s[dmubfw::SHARED_STATE]), (64 << 10, 64 << 10, 0x600));
}

#[test]
fn a_bad_header_and_windows_out_of_bounds_are_refused() {
    let good = real();
    let mut short = good.clone();
    short.truncate(20);
    assert!(matches!(dmubfw::parse(&short), Err(Bad::Header(_))));
    let mut b = good.clone();
    b[32..36].copy_from_slice(&0x1ffu32.to_le_bytes());
    assert_eq!(dmubfw::parse(&b), Err(Bad::InstConst(0x1ff)));
    // A window past its 16 MiB of the DMUB's address space, a trace buffer that leaves no room past its head.
    let mut sizes = dmubfw::sizes(&dmubfw::parse(&good).unwrap(), 0xe600);
    sizes[dmubfw::VBIOS] = 1 << 24;
    assert_eq!(dmubfw::layout(sizes), Err(LayoutBad::Window(dmubfw::VBIOS, 1 << 24)));
    sizes[dmubfw::VBIOS] = 0xe600;
    sizes[dmubfw::TRACE] = 16;
    assert_eq!(dmubfw::layout(sizes), Err(LayoutBad::Trace(16)));
}

const CARD: Ident = Ident { bus: 4, slot: 0, func: 0, vendor: 0x1002, device: 0x7550 };

#[test]
fn the_vfct_walk_is_linuxs() {
    let t = vfct();
    let f = vfct::find(&t, CARD).unwrap();
    assert_eq!((f.image.start, f.image.len(), f.other_bus), (0x4c + 0x1c, 0xe600, None));
    assert_eq!(&t[f.image.clone()], &vbios()[..]);
    // Another bus: matched by identity, said so.
    assert_eq!(vfct::find(&vfct_with(&vbios(), 7, 0x7550), CARD).map(|f| f.other_bus), Ok(Some(7)));
    // Linux's skipping reasons and its ATOM check.
    assert_eq!(vfct::find(&t[..0x40], CARD), Err(vfct::Bad::Short(0x40)));
    assert_eq!(vfct::find(&t[..0x4c + 0x10], CARD), Err(vfct::Bad::HeaderCut(0x4c)));
    assert_eq!(vfct::find(&t[..0x4c + 0x1c + 0x100], CARD), Err(vfct::Bad::ImageCut(0x4c, 0xe600)));
    assert_eq!(vfct::find(&vfct_with(&vbios(), 4, 0x7551), CARD), Err(vfct::Bad::NoMatch));
    let mut bad = vbios();
    bad[1] = 0xAB;
    assert_eq!(vfct::find(&vfct_with(&bad, 4, 0x7550), CARD), Err(vfct::Bad::NotAtom(0xe600)));
    assert!(!vfct::atom(&vbios()[..0x48]) && vfct::atom(&vbios()));
    let mut mota = vbios();
    mota[0x104..0x108].copy_from_slice(b"MOTA");
    assert!(vfct::atom(&mota));
}
