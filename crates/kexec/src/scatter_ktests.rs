//! R-4's ktests of the scattered staging: a Reload takes no block larger than one page, also when the free memory
//! is in single pages, holds nothing of the download outside its frames, refuses an image too large for it before
//! it takes a frame for it, and stages the download's bytes; the new kernel's copy check on real RAM and R-5's
//! start verdict from it.

use crate::boot::Facts;
use crate::copycheck::{self, Part, Start, Verdict};
use crate::elf::{ElfStream, ImageSink, Layout};
use crate::install::check::fnv;
use crate::ktests::{Server, ok_body};
use crate::{boot, stage, testkit, url};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use ktest::{TestResult, kassert, ktest};
use mm_core::{FrameAlloc, FrameStats, KINDS, Kind, Zone};

const SEC: u64 = 1_000_000_000;

/// The frame allocator as Reload sees it, with the largest order and the number of blocks it asked for.
struct Watch {
    max_order: AtomicU32,
    blocks: AtomicU64,
}

static WATCH: Watch = Watch { max_order: AtomicU32::new(0), blocks: AtomicU64::new(0) };

impl Watch {
    fn reset(&self) {
        self.max_order.store(0, Ordering::Relaxed);
        self.blocks.store(0, Ordering::Relaxed);
    }
    fn seen(&self) -> (u32, u64) {
        (self.max_order.load(Ordering::Relaxed), self.blocks.load(Ordering::Relaxed))
    }
}

impl FrameAlloc for Watch {
    fn alloc(&self, order: u32, zone: Zone, kind: Kind) -> Option<u64> {
        self.max_order.fetch_max(order, Ordering::Relaxed);
        self.blocks.fetch_add(1, Ordering::Relaxed);
        mm_core::frames()?.alloc(order, zone, kind)
    }
    fn free(&self, phys: u64, order: u32, kind: Kind) {
        if let Some(f) = mm_core::frames() {
            f.free(phys, order, kind);
        }
    }
    fn stats(&self) -> FrameStats {
        mm_core::frames().map(|f| f.stats()).unwrap_or_default()
    }
}

struct Image(Vec<u8>);
impl ImageSink for Image {
    fn layout(&mut self, l: &Layout) -> Result<(), String> {
        self.0 = vec![0; l.span as usize];
        Ok(())
    }
    fn write(&mut self, off: u64, d: &[u8]) -> Result<(), String> {
        self.0[off as usize..off as usize + d.len()].copy_from_slice(d);
        Ok(())
    }
}

/// Bytes in use: Reload's own kind, and every other kind together.
fn used(s: &FrameStats) -> (u64, u64) {
    let other = s.used_by_kind[Kind::Other as usize];
    (other, (0..KINDS).map(|k| s.used_by_kind[k]).sum::<u64>() - other)
}

/// Without single frames, a Reload into memory cut into single pages would ask for a larger block (max order > 0)
/// or keep the download somewhere besides its frames (on the heap, or in a block taken around its pool: memory in
/// use beyond its frames by the initramfs's size); without the list it would stage other bytes than the download's
/// (image or initramfs). Every frame comes back on drop.
fn scattered() -> TestResult {
    boot::boot_info().ok_or("the kernel does not call kexec::set_boot_info")?;
    let f = mm_core::frames().ok_or("no frame allocator")?;
    let initrd: Vec<u8> = (0..6u32 << 20).map(|i| (i.wrapping_mul(7) % 253) as u8).collect();
    let kernel = testkit::small_kernel();
    // The server first: if it cannot start, nothing of the memory cut below is held.
    let srv = Server::start(23054, vec![("/k", ok_body(&kernel)), ("/i", ok_body(&initrd))])?;
    let start = used(&f.stats()).0;
    let mut taken = Vec::with_capacity(4096);
    for _ in 0..4096 {
        let Some(p) = f.alloc(0, Zone::Normal, Kind::Other) else { break };
        taken.push(p);
    }
    let mut kept = Vec::with_capacity(taken.len() / 2);
    for (i, p) in taken.into_iter().enumerate() {
        if i % 2 == 0 { kept.push(p) } else { f.free(p, 0, Kind::Other) }
    }
    let before = used(&f.stats());
    WATCH.reset();
    let b = url::Bundle { kernel: srv.url("/k"), initrd: Some(srv.url("/i")) };
    let r = stage::stage_with(&b, time::now_ns() + 30 * SEC, u64::MAX, &WATCH);
    let (max, blocks) = WATCH.seen();
    let held = used(&f.stats());
    let checked = r.map_err(|e| format!("{e:?}")).and_then(|st| {
        let s = st.summary.clone();
        let mut img = Image(Vec::new());
        let mut es = ElfStream::new();
        es.feed(&kernel, &mut img).map_err(|e| e.describe())?;
        kassert!(max == 0, "Reload asked the allocator for a block of order {max}");
        kassert!(blocks >= (initrd.len() as u64) / 4096, "only {blocks} frames taken for {} bytes", initrd.len());
        let (own, rest) = (held.0.wrapping_sub(before.0), held.1.wrapping_sub(before.1));
        kassert!(own == s.frames_bytes, "Reload's kind grew by {own} bytes, its frames are {} bytes", s.frames_bytes);
        kassert!(
            (rest as i64) < initrd.len() as i64,
            "memory outside Reload's frames grew by {rest} bytes while it held the staging, the initramfs is {} bytes",
            initrd.len()
        );
        kassert!(s.initrd.map(|i| i.1) == Some(initrd.len() as u64) && s.initrd_fnv == fnv(&initrd), "the staged initramfs is the download");
        kassert!(s.image_fnv == fnv(&img.0), "the staged image is the ELF's segments in place");
        kassert!(st.check().is_ok(), "the jump's checks pass: {:?}", st.check());
        Ok(())
    });
    drop(srv);
    for p in kept {
        f.free(p, 0, Kind::Other);
    }
    checked?;
    let after = used(&f.stats()).0;
    kassert!(after == start, "frames kept after drop: {start} -> {after}");
    Ok(())
}
ktest!("rb.reload.scattered", Safe, scattered);

/// Without the check before the first frame, an image larger than Reload may take (the span is the hostile ELF's
/// word, up to 1 GiB) would take and zero a frame per page until memory runs out, and only then be refused: here
/// the bridge root's frames are the only ones asked for.
fn image_refused_first() -> TestResult {
    boot::boot_info().ok_or("the kernel does not call kexec::set_boot_info")?;
    let kernel = testkit::small_kernel();
    let srv = Server::start(23055, vec![("/k", ok_body(&kernel))])?;
    // The bridge root and its three tables for the stub page, then half the small kernel's 24 KiB span.
    let bridge = 4u64;
    WATCH.reset();
    let r = stage::stage_with(&url::Bundle { kernel: srv.url("/k"), initrd: None }, time::now_ns() + 30 * SEC, (bridge * 4096) + 0x3000, &WATCH);
    let (_, blocks) = WATCH.seen();
    drop(srv);
    match r {
        Ok(_) => Err(String::from("staged with a cap below the image: want a refusal")),
        Err(e) => {
            kassert!(e.text().contains("does not fit: the kernel image"), "refused for another reason: {e:?}");
            kassert!(blocks <= bridge, "{blocks} frames asked for, the bridge root takes {bridge}: frames taken for an image that cannot fit");
            Ok(())
        }
    }
}
ktest!("rb.reload.image_refused_first", Safe, image_refused_first);

/// Red if the copy check misjudges a part on real RAM or its verdicts halt the start for a wrong initramfs alone.
/// `hash_and_judge` on real RAM, as `boot` calls it for both parts: the staged bytes pass, one flipped bit is a
/// Differs, a part shorter here than staged (an image smaller than the note says) is a Differs, and without a note
/// nothing is hashed (the lean kernel's firmware start stays fast). R-5: these verdicts halt the start only for a
/// wrong image, never for a wrong initramfs alone.
fn copy_check() -> TestResult {
    let f = mm_core::frames().ok_or("no frame allocator")?;
    let p = f.alloc(0, Zone::Normal, Kind::Other).ok_or("no frame")?;
    let data: Vec<u8> = (0..4000u32).map(|i| (i % 249) as u8).collect();
    hal::kexec_stub::write_phys(p, &data);
    let want = Part { bytes: data.len() as u64, fnv: fnv(&data) };
    let same = copycheck::hash_and_judge(Some(&want), Some((p, 4000)), false);
    let short = copycheck::hash_and_judge(Some(&want), Some((p, 3000)), false);
    hal::kexec_stub::write_phys(p + 1234, &[data[1234] ^ 0x08]);
    let flipped = copycheck::hash_and_judge(Some(&want), Some((p, 4000)), false);
    let none = copycheck::hash_and_judge(None, Some((p, 4000)), false);
    f.free(p, 0, Kind::Other);
    kassert!(same == (Some(want.fnv), Some(Verdict::Same { bytes: 4000, fnv: want.fnv })), "the staged bytes: {same:?}");
    kassert!(matches!(short.1, Some(Verdict::Differs { want_bytes: 4000, got_bytes: 3000, .. })), "a shorter part: {short:?}");
    kassert!(matches!(flipped.1, Some(Verdict::Differs { want_bytes: 4000, got_bytes: 4000, .. })), "one flipped bit: {flipped:?}");
    kassert!(none == (None, None), "no note, no hash: {none:?}");
    let facts = |copy_image, copy_initrd| Facts { counter: 1, copy_image, copy_initrd, ..Facts::default() };
    kassert!(copycheck::start(&facts(flipped.1, same.1)) == Start::Halt, "a wrong image goes on");
    kassert!(copycheck::start(&facts(same.1, flipped.1)) == Start::Go, "a wrong initramfs alone halts");
    kassert!(copycheck::start(&facts(flipped.1, flipped.1)) == Start::Halt, "both wrong goes on");
    kassert!(copycheck::start(&facts(same.1, same.1)) == Start::Go, "both right halts");
    Ok(())
}
ktest!("rb.reload.copy_check", Safe, copy_check);
