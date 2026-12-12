//! Host tests of R-1/R-2's pure parts: the indirection list (`kimage`) on a fake memory, walked by a model of the
//! stub's copy loop that copies in the same memory in the stub's order (so a destination that overwrites a frame
//! still to be copied shows as wrong bytes), the destination chooser (`dest`), the scattered page tables, the
//! copy check (`copycheck`) with R-5's halt and the count of failed physical accesses (`frames`).

use crate::boot::Facts;
use crate::copycheck::{CopyNote, Part, Start, Verdict, judge, read_only_len, start};
use crate::dest;
use crate::elf::{Layout, Segment};
use crate::frames::Frames;
use crate::install::check::fnv;
use crate::kimage::{DEST, DONE, INDIRECTION, Kimage, ListError, Mem, Overlap, PAGE, PER_FRAME, SOURCE, frames_for, pages_within};
use crate::memmap::{self, Mark};
use crate::tables::{Perm, Tables};
use mm_core::{FrameAlloc, FrameStats, Kind, Zone};
use bootinfo::layout::{DIRECT_MAP_BASE, KERNEL_BASE};
use bootinfo::{MemDesc, memtype};
use std::collections::{HashMap, HashSet};
use std::vec;
use std::vec::Vec;

/// Frames from `pool` (taken from its end), bytes in a map (unwritten bytes read zero); every frame handed out
/// is tracked, so a double free or a frame handed out twice fails the test.
struct Fake {
    bytes: HashMap<u64, Vec<u8>>,
    pool: Vec<u64>,
    live: HashSet<u64>,
}

impl Fake {
    fn new(pool: Vec<u64>) -> Self {
        Fake { bytes: HashMap::new(), pool, live: HashSet::new() }
    }
    fn page(&mut self, f: u64) -> &mut Vec<u8> {
        self.bytes.entry(f & !(PAGE - 1)).or_insert_with(|| vec![0; PAGE as usize])
    }
    fn page_bytes(&self, f: u64) -> Vec<u8> {
        self.bytes.get(&f).cloned().unwrap_or_else(|| vec![0; PAGE as usize])
    }
}

impl Mem for Fake {
    fn alloc(&mut self) -> Option<u64> {
        let f = self.pool.pop()?;
        assert!(self.live.insert(f), "frame {f:#x} handed out twice");
        Some(f)
    }
    fn free(&mut self, f: u64) {
        assert!(self.live.remove(&f), "frame {f:#x} freed but not held");
        self.pool.insert(0, f);
    }
    fn read(&self, phys: u64, out: &mut [u8]) {
        for (i, b) in out.iter_mut().enumerate() {
            let a = phys + i as u64;
            *b = self.bytes.get(&(a & !(PAGE - 1))).map_or(0, |p| p[(a % PAGE) as usize]);
        }
    }
    fn write(&mut self, phys: u64, data: &[u8]) {
        for (i, &b) in data.iter().enumerate() {
            let a = phys + i as u64;
            self.page(a)[(a % PAGE) as usize] = b;
        }
    }
    fn copy_frame(&mut self, from: u64, to: u64) {
        let p = self.page_bytes(from);
        *self.page(to) = p;
    }
}

/// The stub's copy loop (hal::kexec_stub, Linux `swap_pages` without the swap), over the fake memory. Ends at
/// DONE (`true`) or after a bound of entries a list that overwrote itself never reaches DONE within (`false`).
fn walk(m: &mut Fake, head: u64) -> bool {
    let (mut e, mut at, mut dst) = (head, 0u64, 0u64);
    for _ in 0..100_000 {
        let a = e & !(PAGE - 1);
        if e & DEST != 0 {
            dst = a;
        } else if e & INDIRECTION != 0 {
            at = a;
        } else if e & DONE != 0 {
            return true;
        } else if e & SOURCE != 0 {
            m.copy_frame(a, dst);
            dst += PAGE;
        }
        e = m.read_word(at, 0);
        at += 8;
    }
    false
}

fn run_stub(m: &mut Fake, head: u64) {
    assert!(walk(m, head), "the stub's walk did not reach DONE");
}

/// Page `p` of segment `s`: every byte names both.
fn pattern(s: usize, p: u64) -> Vec<u8> {
    (0..PAGE).map(|i| (i as u8) ^ (p as u8).wrapping_mul(7) ^ ((p >> 8) as u8) ^ (s as u8 * 0x55)).collect()
}

/// Stages segments of `pages[i]` pages, each page written with `pattern`, and finishes the list.
fn stage(m: &mut Fake, pages: &[u64]) -> Kimage {
    let mut k = Kimage::new();
    for (s, &n) in pages.iter().enumerate() {
        assert_eq!(k.begin(m).unwrap(), s);
        for p in 0..n {
            let f = m.alloc().expect("pool");
            m.write(f, &pattern(s, p));
            k.add(m, f).unwrap();
        }
    }
    k.finish(m).unwrap();
    k
}

fn assert_copied(m: &Fake, dests: &[u64], pages: &[u64]) {
    for (s, (&d, &n)) in dests.iter().zip(pages).enumerate() {
        for p in 0..n {
            assert!(m.page_bytes(d + p * PAGE) == pattern(s, p), "segment {s} page {p} at {:#x} has other bytes", d + p * PAGE);
        }
    }
}

/// The list frames as the stub walks them: from the head, through each frame's last word (INDIRECTION) until 0.
fn list_frames(m: &Fake, head: u64) -> Vec<u64> {
    let mut v = Vec::new();
    let mut at = head;
    while at != 0 {
        assert_eq!(at & (PAGE - 1), INDIRECTION, "a link is an INDIRECTION entry");
        v.push(at & !(PAGE - 1));
        at = m.read_word(at & !(PAGE - 1), PER_FRAME);
    }
    v
}

fn frames(start: u64, n: u64) -> Vec<u64> {
    (0..n).map(|i| start + i * PAGE).collect()
}

/// The list's words are Linux's: DEST, a SOURCE per page, INDIRECTION in the last word of every list frame,
/// DONE at the end, and exactly as many list frames as the entries need.
#[test]
fn list_entries_follow_linuxs_layout() {
    let pages = [3u64, 1200];
    let mut m = Fake::new(frames(0x100_0000, 2000).into_iter().rev().collect());
    let k = stage(&mut m, &pages);
    let entries = 2 + 3 + 1200 + 1;
    let head = k.head().unwrap();
    assert_eq!(head & (PAGE - 1), INDIRECTION, "the head names the first list frame");
    let list = list_frames(&m, head);
    assert_eq!(list.len(), (entries as usize).div_ceil(PER_FRAME));
    let mut words = Vec::new();
    for &l in &list {
        for w in 0..PER_FRAME {
            words.push(m.read_word(l, w));
        }
    }
    // Every frame Reload holds is a list frame the links reach or a page's source: none is held unlinked.
    let mut reached: HashSet<u64> = list.iter().copied().collect();
    reached.extend(words.iter().filter(|w| *w & (PAGE - 1) == SOURCE).map(|w| w & !(PAGE - 1)));
    assert_eq!(reached, m.live, "the list frames the links reach and the sources are exactly the frames held");
    assert_eq!(words[0] & (PAGE - 1), DEST);
    assert!(words[1..4].iter().all(|w| w & (PAGE - 1) == SOURCE));
    assert_eq!(words[4] & (PAGE - 1), DEST);
    assert!(words[5..1205].iter().all(|w| w & (PAGE - 1) == SOURCE));
    assert_eq!(words[1205], DONE);
}

/// The fetcher's bounds come from the list's own layout: `frames_for` is what a staged segment really takes, and
/// `pages_within` is the largest segment whose pages and list frames fit (one page more does not).
#[test]
fn the_fetchers_bounds_are_the_lists_layout() {
    for p in [1u64, 509, 510, 511, 1200] {
        let mut m = Fake::new(frames(0x100_0000, 2000).into_iter().rev().collect());
        let k = stage(&mut m, &[p]);
        let list = list_frames(&m, k.head().unwrap()).len() as u64;
        assert!(frames_for(p) <= list && list <= frames_for(p) + 1, "{p} pages: {list} list frames (the DONE entry may take one more)");
    }
    assert_eq!((frames_for(0), frames_for(510), frames_for(511)), (1, 1, 2));
    assert_eq!((pages_within(0), pages_within(1), pages_within(2)), (0, 0, 1));
    for f in (0..3000).chain([66_000, 1 << 20]) {
        let n = pages_within(f);
        assert!(n + frames_for(n) <= f || n == 0, "{f} frames: {n} pages do not fit");
        assert!(n + 1 + frames_for(n + 1) > f, "{f} frames: {} pages would fit too", n + 1);
    }
}

/// With destinations nobody stands on, the stub's walk puts every page where it belongs and `place` moves
/// nothing (the frames held stay the same).
#[test]
fn the_stub_copies_every_page_to_its_destination() {
    let pages = [5u64, 700];
    let mut m = Fake::new(frames(0x100_0000, 1000).into_iter().rev().collect());
    let mut k = stage(&mut m, &pages);
    let held = m.live.len();
    let dests = [0x800_0000, 0x900_0000];
    k.place(&mut m, &dests).unwrap();
    assert_eq!(m.live.len(), held, "nothing moved, nothing taken");
    k.verify(&m, &[]).unwrap();
    run_stub(&mut m, k.head().unwrap());
    assert_copied(&m, &dests, &pages);
}

/// Without `place`'s moves the stub's walk overwrites pages it still has to copy; with them every page lands
/// right and no extra frame is held. The hard case: staged frames (sources and list frames) lie inside the
/// destinations, at the wrong places, as they do when the destinations overlap memory the allocator handed out;
/// `place` makes every source its own destination or none (frames never wait aside).
#[test]
fn place_moves_staged_frames_out_of_the_destinations() {
    let pages = [4u64, 600];
    let (img, ird) = (0x200_0000u64, 0x300_0000u64);
    // Staging takes frames inside both destinations, in reverse order (so page i sits on page n-1-i's place),
    // mixed with frames outside them.
    let mut pool: Vec<u64> = Vec::new();
    for i in 0..600 {
        pool.push(ird + i * PAGE);
        if i % 3 == 0 {
            pool.push(0x500_0000 + i * PAGE);
        }
    }
    pool.extend(frames(img, 4));
    pool.extend(frames(0x600_0000, 400));
    let mut m = Fake::new(pool);
    let mut k = stage(&mut m, &pages);
    let list = list_frames(&m, k.head().unwrap());
    assert!(list.iter().any(|&l| (ird..ird + 600 * PAGE).contains(&l)), "the test puts list frames inside a destination");
    // The same staging with only the DEST words written, nothing moved: the stub's walk destroys pages it still
    // has to copy (what `place` exists for).
    let mut raw = Fake { bytes: m.bytes.clone(), pool: Vec::new(), live: HashSet::new() };
    let dest_at = [0usize, 1 + pages[0] as usize];
    for (&i, &d) in dest_at.iter().zip(&[img, ird]) {
        raw.write_word(list[i / PER_FRAME], i % PER_FRAME, d | DEST);
    }
    let done = walk(&mut raw, k.head().unwrap());
    let wrong = (0..600).filter(|&p| raw.page_bytes(ird + p * PAGE) != pattern(1, p)).count();
    assert!(!done || wrong > 0, "without the moves the copy would be right as well: the test shows nothing");
    let held = m.live.len();
    k.place(&mut m, &[img, ird]).unwrap();
    assert_eq!(m.live.len(), held, "place holds as many frames as before");
    k.verify(&m, &[]).unwrap();
    assert_eq!(k.fnv(&m, 1, 600 * PAGE), fnv(&(0..600).flat_map(|p| pattern(1, p)).collect::<Vec<u8>>()));
    run_stub(&mut m, k.head().unwrap());
    assert_copied(&m, &[img, ird], &pages);
}

/// After `place`, a frame the allocator hands out inside a destination becomes that page's frame (its content
/// copied in) and the frame it held is handed out instead: what Reload takes for the tables and the stack is
/// never a destination.
#[test]
fn frames_taken_after_place_are_never_destinations() {
    let pages = [2u64, 50];
    let (img, ird) = (0x200_0000u64, 0x300_0000u64);
    let windows = [(img, img + pages[0] * PAGE), (ird, ird + pages[1] * PAGE)];
    let mut pool = frames(0x100_0000, 60);
    pool.reverse();
    let mut m = Fake::new(pool);
    let mut k = stage(&mut m, &pages);
    k.place(&mut m, &[img, ird]).unwrap();
    // The next frames the allocator has are inside the initramfs destination.
    m.pool.extend(frames(ird, 50));
    let mut taken = Vec::new();
    // 7 frames are left in the pool besides the 50 inside the destination.
    for _ in 0..57 {
        let f = k.alloc_outside(&mut m).unwrap();
        assert!(windows.iter().all(|&(s, e)| f < s || f >= e), "{f:#x} is a destination");
        taken.push(f);
    }
    k.verify(&m, &taken).unwrap();
    run_stub(&mut m, k.head().unwrap());
    assert_copied(&m, &[img, ird], &pages);
}

/// `verify` names each broken rule: destinations that overlap, a source on another page's destination, a frame
/// Reload holds outside the list (tables, stack) inside a destination.
#[test]
fn verify_refuses_every_overlap() {
    let pages = [2u64, 3];
    let mut m = Fake::new(frames(0x100_0000, 20).into_iter().rev().collect());
    let mut k = stage(&mut m, &pages);
    k.place(&mut m, &[0x200_0000, 0x200_1000]).unwrap();
    assert!(matches!(k.verify(&m, &[]), Err(Overlap::Windows { .. })), "overlapping destinations");

    let mut m = Fake::new(frames(0x100_0000, 20).into_iter().rev().collect());
    let mut k = stage(&mut m, &pages);
    k.place(&mut m, &[0x200_0000, 0x300_0000]).unwrap();
    k.verify(&m, &[]).unwrap();
    assert_eq!(k.verify(&m, &[0x300_2000]), Err(Overlap::Other(0x300_2000)), "a table frame inside the initramfs destination");
    // Page 0 of the image now names page 1's destination as its source.
    let l = k.head().unwrap() & !(PAGE - 1);
    m.write_word(l, 1, 0x200_1000 | SOURCE);
    assert_eq!(k.verify(&m, &[]), Err(Overlap::Source { frame: 0x200_1000, dest: 0x200_0000 }));
}

/// A refused Reload gives every frame back, placed or not, and a list out of memory frees what it got.
#[test]
fn release_gives_every_frame_back() {
    let mut m = Fake::new(frames(0x100_0000, 900).into_iter().rev().collect());
    let mut k = stage(&mut m, &[3, 600]);
    k.place(&mut m, &[0x200_0000, 0x300_0000]).unwrap();
    k.release(&mut m);
    assert!(m.live.is_empty(), "{} frames kept", m.live.len());

    let mut m = Fake::new(frames(0x100_0000, 10).into_iter().rev().collect());
    let mut k = Kimage::new();
    k.begin(&mut m).unwrap();
    let mut refused = None;
    for _ in 0..20 {
        let Some(f) = m.alloc() else { break };
        if let Err(e) = k.add(&mut m, f) {
            refused = Some(e);
            break;
        }
    }
    assert!(refused.is_none_or(|e| e == ListError::NoMemory));
    k.release(&mut m);
    assert!(m.live.is_empty());
    assert_eq!(k.place(&mut m, &[0x200_0000]), Err(ListError::Misuse), "an unfinished list is not placed");
}

/// A destination over the running kernel's own memory is taken (its image and the replaced initramfs are free
/// once it stopped); KEEP pages, a kept module, ACPI, MMIO and the first MiB never are, nor a bridge-root frame;
/// the largest goes highest.
#[test]
fn destinations_top_down_in_memory_free_after_the_hand_over() {
    let mb = 1u64 << 20;
    let map = vec![
        d(memtype::CONVENTIONAL, 0, 0xA0000),
        d(memtype::CONVENTIONAL, 0x10_0000, 0x3000_0000 - 0x10_0000),
        d(memtype::BITS_KERNEL, 0x3000_0000, 32 * mb),
        d(memtype::BOOT_SERVICES_DATA, 0x3200_0000, 32 * mb),
        d(memtype::BITS_MODULE, 0x3400_0000, 16 * mb),
        d(memtype::BITS_KEEP, 0x3500_0000, PAGE),
        d(memtype::ACPI_NVS, 0x3500_1000, 0xFF_F000),
        d(memtype::MMIO, 0xE000_0000, 0x1000_0000),
    ];
    let free = memmap::free_ranges(&memmap::rebuild(map.iter().copied(), &[], &[]).unwrap());
    assert_eq!(free, vec![(0, 0xA0000), (0x10_0000, 0x3400_0000)], "the old image joins the free memory around it; the kept module, KEEP, ACPI, MMIO do not");
    let got = dest::choose(&free, &[30 * mb, 180 * mb]).unwrap();
    assert_eq!(got[1], 0x3400_0000 - 180 * mb, "the initramfs at the top");
    assert_eq!(got[0], got[1] - 30 * mb, "the image right below");
    assert!(got[1] <= 0x3000_0000 && got[1] + 180 * mb >= 0x3200_0000, "the initramfs lies over the running kernel's image");
    // Of two ranges that both fit, the higher one, at its top.
    let two = [(0x10_0000, 0x1000_0000), (0x2000_0000, 0x3000_0000)];
    assert_eq!(dest::choose(&two, &[16 * mb]), Some(vec![0x3000_0000 - 16 * mb]), "the higher range");
    // A bridge-root frame, marked as page tables as `stage` does: the range below it is the highest that fits.
    let bridge = memmap::frame_marks(&[0x3300_0000], memtype::BITS_PAGETABLE);
    let around = memmap::free_ranges(&memmap::rebuild(map.iter().copied(), &[], &bridge).unwrap());
    assert_eq!(dest::choose(&around, &[30 * mb]), Some(vec![0x3300_0000 - 30 * mb]));
    // Nothing below 1 MiB, nothing that does not fit.
    assert_eq!(dest::choose(&[(0, 0xA0000)], &[PAGE]), None);
    assert_eq!(dest::choose(&free, &[2 << 30]), None);
    assert_eq!(dest::choose(&free, &[600 * mb, 300 * mb]), None, "both together do not fit");
}

fn d(ty: u32, phys: u64, len: u64) -> MemDesc {
    MemDesc { ty, phys, virt: 0, pages: len / PAGE, attr: 0 }
}

/// Table pages in scattered frames give the same translations as in one block, and each entry points at the
/// frame its page was given.
#[test]
fn page_tables_in_scattered_frames() {
    let ram = [(0x10_0000u64, 0x8000_0000u64)];
    let build = |frames: Vec<u64>| {
        let mut t = Tables::new(frames[0], frames[1..].to_vec(), true);
        t.map_range(KERNEL_BASE, 0x4000_0000, 0x3000, Perm { write: false, exec: true, pat1: false }).unwrap();
        t.map_direct(&ram).unwrap();
        t.map_range(0x7E11_F000, 0x7E11_F000, PAGE, Perm { write: false, exec: true, pat1: false }).unwrap();
        t
    };
    let block = build(frames(0x5000_0000, 64));
    let scattered: Vec<u64> = (0..64u64).map(|i| 0x6000_0000 + (63 - i) * 3 * PAGE).collect();
    let s = build(scattered.clone());
    assert_eq!(s.used(), block.used());
    assert_eq!(s.pml4(), scattered[0]);
    assert_eq!(s.frames_used(), &scattered[..s.used()]);
    for v in [KERNEL_BASE, KERNEL_BASE + 0x2FFF, DIRECT_MAP_BASE + 0x10_0000, DIRECT_MAP_BASE + 0x7FFF_F000, 0x7E11_F000, KERNEL_BASE + 0x3000] {
        assert_eq!(s.translate(v), block.translate(v), "{v:#x}");
    }
    let bytes = s.bytes();
    let pml4_kernel = u64::from_le_bytes(bytes[511 * 8..512 * 8].try_into().unwrap());
    assert_eq!(pml4_kernel & 0x000F_FFFF_FFFF_F000, scattered[1], "the PML4 points at the frame of page 1");
    let full = Tables::new(0x6000_0000, Vec::new(), true).map_direct(&ram);
    assert!(full.is_err(), "a pool of one frame is reported full");
}

/// Table frames become BITS_PAGETABLE marks, adjacent ones joined, so scattered frames cost a mark each and
/// neighbours none.
#[test]
fn table_frames_as_marks() {
    let m = memmap::frame_marks(&[0x5000_2000, 0x5000_0000, 0x5000_1000, 0x6000_0000], memtype::BITS_PAGETABLE);
    assert_eq!(m, vec![
        Mark { start: 0x5000_0000, end: 0x5000_3000, ty: memtype::BITS_PAGETABLE },
        Mark { start: 0x6000_0000, end: 0x6000_1000, ty: memtype::BITS_PAGETABLE },
    ]);
}

/// Without the size compare a part of the right hash but another length would pass; without the hash one changed
/// byte would. The note carries both parts and an emptied one checks nothing.
#[test]
fn the_copy_check_notices_a_changed_byte() {
    let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    let want = Part { bytes: data.len() as u64, fnv: fnv(&data) };
    let note = CopyNote { image: Part { bytes: 77, fnv: 0x1234 }, initrd: want };
    assert_eq!(CopyNote::parse(&note.encode()), Some(note));
    assert_eq!(CopyNote::parse(&[]), None, "an emptied note checks nothing");
    assert_eq!(CopyNote::parse(&note.encode()[..16]), None, "a note of another size is no note");
    assert_eq!(judge(&want, data.len() as u64, Some(fnv(&data))), Verdict::Same { bytes: want.bytes, fnv: want.fnv });
    let mut bad = data.clone();
    bad[7777] ^= 0x10;
    assert!(matches!(judge(&want, bad.len() as u64, Some(fnv(&bad))), Verdict::Differs { .. }), "one flipped bit");
    let longer = data.len() as u64 + 1;
    assert!(
        matches!(judge(&want, longer, Some(want.fnv)), Verdict::Differs { got_bytes, .. } if got_bytes == longer),
        "the same hash at another length"
    );
    assert_eq!(judge(&want, data.len() as u64, None), Verdict::Unreadable);
    assert_eq!(judge(&Part { bytes: 0, fnv: 0 }, 123, Some(1)), Verdict::NotCopied);
}

/// Only an image that differs halts; red if a wrong initramfs, an unhashable image or no note stops the start.
/// R-5: a wrong initramfs alone, an image that could not be hashed, nothing to check and no note (a firmware
/// start) go on.
#[test]
fn only_a_wrong_image_halts_the_start() {
    let same = Some(Verdict::Same { bytes: 4096, fnv: 7 });
    let differs = Some(Verdict::Differs { want_bytes: 4096, want_fnv: 7, got_bytes: 4096, got_fnv: 8 });
    let f = |copy_image, copy_initrd| Facts { counter: 3, copy_image, copy_initrd, ..Facts::default() };
    assert_eq!(start(&f(differs, same)), Start::Halt, "a wrong image");
    assert_eq!(start(&f(differs, differs)), Start::Halt, "both wrong: the image decides");
    assert_eq!(start(&f(differs, None)), Start::Halt, "a wrong image without an initramfs check");
    assert_eq!(start(&f(same, differs)), Start::Go, "a wrong initramfs alone");
    assert_eq!(start(&f(Some(Verdict::Unreadable), differs)), Start::Go, "an image that could not be hashed");
    assert_eq!(start(&f(Some(Verdict::NotCopied), same)), Start::Go, "no image part to check");
    assert_eq!(start(&f(same, same)), Start::Go);
    assert_eq!(start(&Facts::default()), Start::Go, "a firmware start: no note");
}

/// Red if R-5's halt could come after a disk binds or no longer follows start's verdict alone.
/// main binds the PCI drivers only after every init level, and kexec.handover halts on start's verdict right after
/// the copy lines.
/// The halt sits in a Subsys initcall (ktest `rb.reload.halt_order` checks the initcalls); this is the rest of its
/// order. The halt itself diverges, so no test runs it.
#[test]
fn the_kernel_binds_its_drivers_after_the_init_levels() {
    let main = include_str!("../../../kernel/src/main.rs");
    let levels = main.find("kreg::run_level(level").expect("main runs the init levels");
    let bind = main.find("pci::bind_drivers()").expect("main binds the PCI drivers");
    assert!(levels < bind, "pci::bind_drivers comes before the init levels: R-5's halt would come after the disks");
    assert_eq!(main.matches("pci::bind_drivers()").count(), 1, "one place binds the drivers");
    // Whitespace folded, so a reflow keeps it green, but a dead or extra condition on the halt turns it red.
    let boot = include_str!("boot.rs");
    let body = &boot[boot.find("fn handover_event()").expect("the handover initcall")..boot.find("fn halt_wrong_image(").expect("the halt")];
    let body: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let block = "copy_event(&f); if crate::copycheck::start(&f) == crate::copycheck::Start::Halt { halt_wrong_image(&f); } Ok(())";
    assert!(body.contains(block), "kexec.handover must halt on start's verdict alone, right after the copy lines");
    assert_eq!(body.matches("halt_wrong_image(").count(), 1, "one call of the halt");
}

/// R-6 to R-8: the halt's own order, read from its source (it diverges, so no test runs it): the action is the
/// panic settings' (`crash::action`, no own delay), the record's lines and the watchdog's grace come before the
/// sentence that names what ends the halt, and the record is completed after the other CPUs stopped, right before
/// the end the settings name.
#[test]
fn the_halt_ends_by_the_panic_settings_and_leaves_its_record() {
    let boot = include_str!("boot.rs");
    let at = boot.find("fn halt_wrong_image(").expect("the halt");
    let end = at + boot[at..].find("\n}\n").expect("the halt's end");
    let body: String = boot[at..end].split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(body.contains("let action = crash::action();"), "R-7: the halt takes the panic settings");
    assert!(!body.contains("decide(") && !body.contains("DEFAULT_DELAY_S") && !body.contains("MODE_DEFAULT"), "R-7: no own mode or delay");
    let order = [
        "halt::Record::open()",
        "halt::lines(reload, &[(\"image\", f.copy_image), (\"initrd\", f.copy_initrd)])",
        "rec.watchdog(action)",
        "halt::then(action, watchdog)",
        "hal::cpu::disable_interrupts();",
        "crash::stop_others(); rec.commit(); crash::finish(action)",
    ];
    let mut from = 0;
    for step in order {
        let i = body[from..].find(step).unwrap_or_else(|| panic!("{step:?} missing or out of order in the halt"));
        from += i + step.len();
    }
}

fn seg(vaddr: u64, memsz: u64, flags: u32) -> Segment {
    Segment { vaddr, offset: 0, filesz: memsz, memsz, flags }
}

/// The image's part the new kernel never writes ends below the first page a writable segment touches: this
/// kernel's shape (code, read-only data, data, bss) checks code and read-only data; read-only data sharing its
/// last page with data, or lying above a writable segment, is left out; an image with no writable segment is
/// read-only whole, one with nothing read-only below its data has nothing to check.
#[test]
fn the_read_only_part_of_the_image() {
    let lo = 0xFFFF_FFFF_8000_0000u64;
    let l = |segs: Vec<Segment>| Layout { entry: lo, lo, span: 0x10_0000, segs };
    assert_eq!(read_only_len(&l(vec![seg(lo, 0x1888, 5), seg(lo + 0x2000, 0x769, 4), seg(lo + 0x3000, 0x38, 6), seg(lo + 0x4000, 0xBA, 6)])), 0x2769);
    assert_eq!(read_only_len(&l(vec![seg(lo, 0x1888, 5), seg(lo + 0x2000, 0x300, 4), seg(lo + 0x2300, 0x100, 6)])), 0x1888, "rodata's page is writable");
    assert_eq!(read_only_len(&l(vec![seg(lo, 0x1000, 5), seg(lo + 0x1000, 0x1000, 6), seg(lo + 0x2000, 0x500, 4)])), 0x1000, "above the data");
    assert_eq!(read_only_len(&l(vec![seg(lo, 0x1000, 5), seg(lo + 0x1000, 0x800, 4)])), 0x1800);
    assert_eq!(read_only_len(&l(vec![seg(lo, 0x1000, 6), seg(lo + 0x1000, 0x800, 5)])), 0);
}

/// A frame allocator with nothing to give: `Frames` is used here for its physical accesses only.
struct NoFrames;
impl FrameAlloc for NoFrames {
    fn alloc(&self, _: u32, _: Zone, _: Kind) -> Option<u64> {
        None
    }
    fn free(&self, _: u64, _: u32, _: Kind) {}
    fn stats(&self) -> FrameStats {
        FrameStats::default()
    }
}
static NO_FRAMES: NoFrames = NoFrames;

/// Without the count a physical access hal refuses (a range past the end of the address space, a frame copied
/// onto itself) would leave a frame without its bytes and nothing would say so; `stage` refuses a Reload with
/// any (`check_staged`).
#[test]
fn failed_physical_accesses_are_counted() {
    let mut m = Frames::new(&NO_FRAMES, u64::MAX);
    m.write(0x1000, &[1, 2]);
    m.copy_frame(0x1000, 0x2000);
    assert_eq!(m.faults(), None, "accesses hal takes");
    m.write(u64::MAX - 3, &[0; 8]);
    m.read(u64::MAX - 1, &mut [0; 4]);
    m.copy_frame(0x3000, 0x3000);
    m.zero(u64::MAX, 2);
    assert_eq!(m.faults(), Some((4, u64::MAX - 3)), "four refused, the first one's address");
}

/// Without the bound a write past the segment's last page would take the next list entry (a DEST, or a word past
/// the list) for a frame address and write there; the fake memory stays untouched.
#[test]
fn a_write_past_the_segment_is_refused() {
    let mut m = Fake::new(frames(0x100_0000, 10).into_iter().rev().collect());
    let k = stage(&mut m, &[2]);
    let bytes = m.bytes.clone();
    assert!(!k.write(&mut m, 0, 2 * PAGE - 1, &[1, 2]), "one byte past the end");
    assert!(!k.write(&mut m, 0, u64::MAX, &[1]), "an offset that overflows");
    assert!(m.bytes == bytes, "nothing written");
    assert!(k.write(&mut m, 0, 2 * PAGE - 2, &[1, 2]), "the last two bytes are the segment's");
}
