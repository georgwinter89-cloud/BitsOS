//! Staging a new kernel in the running one (R-1 to R-3): fetch (NW-3's HTTP GET, or a stick generation's files),
//! check, stream it into single frames recorded in an indirection list (`kimage`, `fetch`), choose where the
//! stub will copy it (`dest`), build its page tables and BootInfo. Nothing of the running kernel changes until
//! `Staged::jump`; dropping a `Staged` gives every frame back. A Reload from a URL and the start of a stored
//! generation (`stage_generation`, `install::system_tool`) both go this one way.

use crate::copycheck::{self, CopyNote, Part};
use crate::elf::{PF_W, PF_X};
use crate::fetch::{self, FileRef, Kernel};
use crate::frames::{Frames, RESERVE, Staging, budget, no_memory};
use crate::handover::{self, NewBoot};
use crate::kimage::{ListError, Mem, PAGE};
use crate::memmap::{self, Mark};
use crate::tables::{self, Perm, Tables};
use crate::url::Bundle;
use crate::{boot, dest};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use bootinfo::layout::{DIRECT_MAP_BASE, KERNEL_BASE, VMAP_BASE};
use bootinfo::{BootInfo, KernelImage, MemDesc, PageTables, PixelFormat, memtype};
use mm_core::FrameAlloc;
use zeroize::Zeroize;

/// The new kernel seeds its heap from its largest free descriptor and needs 4 x 8 MiB there
/// (`kernel/src/main.rs`); Reload asks for twice that so the new kernel has room to start.
pub const MIN_LARGEST_FREE: u64 = 64 << 20;
/// What a Reload needs before it fetches anything: the fetch's socket buffers (~1.4 MiB, NW-3) and the smallest
/// image. Below this it is refused before a connection is opened.
pub const START_NEED: u64 = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageError {
    /// Refused before anything was fetched (the caller's fault or a rule).
    Refused(String),
    /// Fetching failed (network, HTTP status).
    Fetch(String),
    /// The fetched bytes are not a kernel this machine can start, or do not fit.
    Bad(String),
    /// Something of the running kernel is missing (BootInfo, stub page, ...).
    NotReady(String),
}

impl StageError {
    pub fn text(&self) -> &str {
        match self {
            StageError::Refused(s) | StageError::Fetch(s) | StageError::Bad(s) | StageError::NotReady(s) => s,
        }
    }
}

/// What the answer and the log say about a staged kernel. Addresses are where the stub copies to.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub counter: u32,
    pub kernel_url: String,
    pub kernel_file_bytes: u64,
    /// RB-11: the kernel id (FNV-1a 64 of the KERNEL file), handed to the new kernel in the crash page's marker.
    pub kernel_fnv: u64,
    pub entry: u64,
    pub span: u64,
    pub image_phys: u64,
    /// FNV-1a 64 of the image as staged (span bytes, read through the list as the stub copies it).
    pub image_fnv: u64,
    /// R-4: the image's read-only part as staged (`copycheck::read_only_len` bytes), which the new kernel checks.
    pub image_ro: Part,
    pub initrd: Option<(u64, u64)>,
    /// FNV-1a 64 of the initramfs: of the download, and the same of the staged frames (checked).
    pub initrd_fnv: u64,
    pub initrd_kept: bool,
    pub table_pages: usize,
    pub bootinfo_bytes: usize,
    pub bootinfo_capacity: usize,
    /// Everything Reload holds for this staging: list, source frames, tables, stack, bridge root.
    pub frames_bytes: u64,
    pub new_free: u64,
    pub new_largest: u64,
    pub tsc_hz: u64,
}

pub struct Staged {
    st: Staging,
    kernel_root: u64,
    pub summary: Summary,
    stub_phys: u64,
    root: u64,
    entry: u64,
    stack_top: u64,
    list_head: u64,
    bootinfo_phys: u64,
    bootinfo: Vec<u8>,
    /// RB-9: the GENERATION record the new kernel gets (a Reload into another stick generation); None: the
    /// running one's (RB-10 may still hand it on as confirmed).
    pub(crate) generation: Option<bootinfo::Generation>,
}

/// RB-18: a Reload that stops after `refresh::apply` leaves no stick secrets in this kernel's freed heap.
impl Drop for Staged {
    fn drop(&mut self) {
        self.bootinfo.zeroize();
    }
}

impl Staged {
    /// The BootInfo the new kernel will get (tests read it back).
    pub fn bootinfo_bytes(&self) -> &[u8] {
        &self.bootinfo
    }

    /// RB-10: swaps in a rebuilt BootInfo (`refresh::apply`); returns the one it replaces.
    pub(crate) fn replace_bootinfo(&mut self, b: Vec<u8>) -> Vec<u8> {
        self.summary.bootinfo_bytes = b.len();
        core::mem::replace(&mut self.bootinfo, b)
    }

    fn handoff(&self) -> hal::kexec_stub::Handoff<'_> {
        hal::kexec_stub::Handoff {
            kernel_root: self.kernel_root,
            stub_phys: self.stub_phys,
            new_root: self.root,
            entry: self.entry,
            stack_top: self.stack_top,
            bootinfo_phys: self.bootinfo_phys,
            bootinfo_capacity: self.summary.bootinfo_capacity as u64,
            bootinfo: &self.bootinfo,
            list_head: self.list_head,
        }
    }

    /// Every check the jump makes, run before the devices are quiesced (a refusal leaves the kernel working).
    pub fn check(&self) -> Result<(), hal::kexec_stub::StubError> {
        hal::kexec_stub::check(&self.handoff())
    }

    /// Into the new kernel. Returns only if the last checks fail (nothing was written then).
    pub fn jump(mut self) -> hal::kexec_stub::StubError {
        // R-4: the new kernel checks the image and the initramfs it got against the hashes of what was staged.
        let initrd = Part { bytes: self.summary.initrd.map_or(0, |i| i.1), fnv: self.summary.initrd_fnv };
        let note = CopyNote { image: self.summary.image_ro, initrd };
        let noted = crate::crash::hand_on_note(copycheck::TAG, &note.encode());
        if !noted {
            klog::try_event!(Warn, "kexec", "reload.copy_note_not_handed"; "no crash-page note slot of this boot: the next kernel will not check what the stub copied");
            klog::drain_deferred(usize::MAX);
        }
        // RB-11: the new kernel learns which KERNEL file it is from this boot's crash-page marker.
        let handoff = self.handoff();
        let e = crate::crash::jump_handing_on(self.summary.kernel_fnv, || match hal::kexec_stub::jump(&handoff) {
            Ok(never) => match never {},
            Err(e) => e,
        });
        // No note of a jump that did not happen for a later one to inherit (an emptied note checks nothing).
        if noted && !crate::crash::hand_on_note(copycheck::TAG, &[]) {
            klog::try_event!(Warn, "kexec", "reload.copy_note_take_back_failed"; "the copy note of a Reload that did not happen stays");
        }
        // The devices are quiesced; keep the frames out of use rather than hand them to a stopped system.
        self.st.forget();
        e
    }
}

/// The root the jump runs on until the stub loads the new kernel's: one frame with the running kernel's half
/// (shared with every root, so code, stacks and the direct map translate as in the live tables,
/// `hal::paging::init_root`) and the `KEEP` stub page identity-mapped, read-only and executable, as bitsboot
/// maps it. MM-2's own kernel tables have no lower half, and bitsboot's tables (recorded by `set_boot_info`) lack
/// the vmap stacks threads run on, so neither can be used as it is. Its frames belong to `frames`.
fn bridge_root(frames: &mut Frames, stub: u64) -> Result<u64, StageError> {
    let kroot = hal::paging::kernel_root()
        .or_else(boot::kernel_root)
        .ok_or_else(|| StageError::NotReady(String::from("no kernel root recorded")))?;
    let root = frames.take_own().ok_or_else(|| StageError::Bad(String::from("does not fit: no frame for the jump's page-table root")))?;
    if !hal::paging::init_root(kroot, root) {
        return Err(StageError::NotReady(format!("the jump's page-table root cannot be built from the kernel root {kroot:#x}")));
    }
    let mut alloc = || frames.take_own();
    hal::paging::map_4k(root, stub, stub, hal::paging::PageFlags(hal::paging::PageFlags::PRESENT), &mut alloc)
        .map_err(|e| StageError::NotReady(format!("the KEEP stub page {stub:#x} cannot be mapped for the jump: {e:?}")))?;
    hal::kexec_stub::check_stub_tables(root, stub)
        .map_err(|e| StageError::NotReady(format!("the KEEP stub page {stub:#x} is not usable: {e:?}")))?;
    Ok(root)
}

/// Whether the jump's page-table root can be built now and passes the stub checks, and whether the other CPUs
/// can be stopped (`reload_info`); the frames go back at once. Running on an AP is fine: the Reload's last phase
/// moves to CPU 0 itself (`tool::go`).
pub fn stub_ready(stub: u64) -> Result<(), String> {
    let pool = mm_core::frames().ok_or_else(|| String::from("no frame allocator"))?;
    let mut frames = Frames::new(pool, u64::MAX);
    bridge_root(&mut frames, stub).map_err(|e| String::from(e.text()))?;
    match hal::kexec_stub::check_cpus() {
        Ok(()) | Err(hal::kexec_stub::StubError::NotBootCpu { .. }) => Ok(()),
        Err(e) => Err(format!("{e:?}")),
    }
}

fn pool() -> Result<&'static dyn FrameAlloc, StageError> {
    mm_core::frames().ok_or_else(|| StageError::NotReady(String::from("no frame allocator")))
}

/// Fetches, checks and stages the bundle. `deadline_ns`: the MCP call's deadline (the fetch ends before it).
pub fn stage(b: &Bundle, deadline_ns: u64) -> Result<Staged, StageError> {
    stage_with(b, deadline_ns, u64::MAX, pool()?)
}

/// `stage` with the memory Reload may take capped at `cap` bytes (every frame counts) and its frames taken from
/// `frames` (the frame allocator; ktests prove the refusal with a small cap and watch the orders asked for).
pub fn stage_with(b: &Bundle, deadline_ns: u64, cap: u64, frames: &'static dyn FrameAlloc) -> Result<Staged, StageError> {
    let initrd = b.initrd.clone().map(FileRef::Url);
    stage_files(&FileRef::Url(b.kernel.clone()), initrd.as_ref(), None, deadline_ns, cap, frames)
}

/// RB-9: stages generation `record.number`'s KERNEL and INITRD from the boot stick (`system_pin ... now`); the
/// new kernel gets `record` as its GENERATION record (what bitsboot would hand it at the next start).
pub fn stage_generation(record: bootinfo::Generation, deadline_ns: u64, cap: u64) -> Result<Staged, StageError> {
    let n = record.number;
    let (k, i) = (FileRef::Stick { generation: n, name: "KERNEL" }, FileRef::Stick { generation: n, name: "INITRD" });
    stage_files(&k, Some(&i), Some(record), deadline_ns, cap, pool()?)
}

fn list_refused(what: &str, e: ListError, st: &Staging) -> StageError {
    match e {
        ListError::NoMemory => StageError::Bad(no_memory(what, PAGE, st.mem.left())),
        ListError::Misuse => StageError::Bad(format!("{what}: the indirection list was used out of order (a bug)")),
    }
}

/// A frame that is no destination, held by `st.mem` from now on (stack, tables).
fn take_outside(st: &mut Staging, what: &str) -> Result<u64, StageError> {
    let f = st.list.alloc_outside(&mut st.mem).map_err(|e| list_refused(what, e, st))?;
    st.mem.adopt(f);
    Ok(f)
}

fn stage_files(
    kernel: &FileRef,
    initrd_from: Option<&FileRef>,
    generation: Option<bootinfo::Generation>,
    deadline_ns: u64,
    cap: u64,
    pool: &'static dyn FrameAlloc,
) -> Result<Staged, StageError> {
    let spare = budget();
    if spare < START_NEED {
        return Err(StageError::Bad(format!(
            "does not fit: the running kernel can spare {} KiB (free memory beyond its {} MiB reserve); a Reload needs {} MiB to start",
            spare / 1024,
            RESERVE >> 20,
            START_NEED >> 20
        )));
    }
    let (bi, bi_phys) = boot::boot_info().ok_or_else(|| StageError::NotReady(String::from(
        "the kernel did not hand its BootInfo to kexec (kexec::set_boot_info, desk change request of RB-5a)",
    )))?;
    let stub = bi.reload_stub().ok_or_else(|| StageError::NotReady(String::from("BootInfo has no RELOAD_STUB page")))?.phys;
    let mut st = Staging::new(pool, spare.min(cap));
    // The page and tables only: staging (and a dry run) works with the APs up; the jump checks the CPUs.
    let kernel_root = bridge_root(&mut st.mem, stub)?;
    let old: Vec<MemDesc> = bi.memory_map().ok_or_else(|| StageError::NotReady(String::from("BootInfo has no memory map")))?.iter().collect();
    // The jump writes the stub page and the new BootInfo raw; both must be bitsboot's KEEP pages, whatever the
    // RELOAD_STUB record and the header's capacity field (bytes 20..24) say.
    let capacity = handover::capacity(&bi);
    if capacity < bi.total_size() {
        return Err(StageError::NotReady(format!(
            "the BootInfo header names a KEEP block of {capacity} bytes, smaller than the BootInfo itself ({} bytes)",
            bi.total_size()
        )));
    }
    let keep = |start: u64, len: u64| {
        start.checked_add(len).is_some_and(|end| memmap::covered_by(old.iter().copied(), start, end, memtype::BITS_KEEP))
    };
    if !keep(stub, PAGE) {
        return Err(StageError::NotReady(format!("the RELOAD_STUB page {stub:#x} is not a BITS_KEEP page of the memory map")));
    }
    if !keep(bi_phys, capacity as u64) {
        return Err(StageError::NotReady(format!(
            "the BootInfo block {bi_phys:#x} + {capacity} bytes is not wholly BITS_KEEP memory (header capacity field wrong?)"
        )));
    }
    if initrd_from.is_none() && handover::old_initrds(&bi).is_empty() {
        klog::event!(Warn, "kexec", "reload.no_initrd"; "no initramfs given and none running: the new kernel starts without one");
    }

    let k = fetch::fetch_kernel(kernel, &mut st, deadline_ns)?;
    klog::event!(Info, "kexec", "reload.fetched", what = "kernel", bytes = k.file_bytes, span = k.layout.span, entry = klog::Hex(k.layout.entry), fnv = klog::Hex(k.fnv));
    if initrd_from.is_none() && crate::boot::initrd_released() && !handover::old_initrds(&bi).is_empty() {
        // INT-A1 (after the kernel's own checks): the running initramfs was given back to the allocator after it was unpacked into tmpfs; its
        // frames may hold anything now, so it cannot be handed on.
        klog::event!(Warn, "kexec", "reload.initrd_released"; "the running initramfs was released after unpacking; the reload needs an initrd URL");
        return Err(StageError::NotReady(String::from(
            "the running initramfs was released after it was unpacked into tmpfs: give initrd=<url> or a bundle directory url ending in / (KERNEL + INITRD)",
        )));
    }
    let initrd = match initrd_from {
        Some(u) => {
            let (seg, size, fnv) = fetch::fetch_initrd(u, &mut st, deadline_ns)?;
            klog::event!(Info, "kexec", "reload.fetched", what = "initrd", bytes = size, fnv = klog::Hex(fnv));
            Some(Initrd { seg, size, fnv })
        }
        None => None,
    };
    st.list.finish(&mut st.mem).map_err(|e| list_refused("the list's end", e, &st))?;

    let release = if initrd.is_some() { handover::old_initrds(&bi) } else { Vec::new() };
    let (image, initrd) = place_new_kernel(&mut st, &old, &release, &k, initrd)?;
    // Stack and tables lie outside every destination: the stub runs on them while it copies.
    let stack = take_outside(&mut st, "the boot stack")?;
    let (t, top) = build_tables(&mut st, &bi, &old, &k, image, stub)?;
    let (image_fnv, image_ro) = check_staged(&st, &bi, bi_phys, capacity, stub, &k, initrd.map(|i| i.0))?;

    let image_bytes = st.list.pages(k.seg) * PAGE;
    let mut marks = alloc::vec![
        Mark { start: image, end: image + image_bytes, ty: memtype::BITS_KERNEL },
        Mark { start: stack, end: stack + PAGE, ty: memtype::BITS_KERNEL },
    ];
    marks.extend(memmap::frame_marks(t.frames_used(), memtype::BITS_PAGETABLE));
    if let Some((i, at)) = initrd {
        marks.push(Mark { start: at, end: at + i.size.next_multiple_of(PAGE), ty: memtype::BITS_MODULE });
    }
    marks.sort_by_key(|m| m.start);
    let map = memmap::rebuild(old.iter().copied(), &release, &marks).map_err(|e| StageError::Bad(format!("memory map: {e:?}")))?;
    let (new_free, new_largest) = memmap::free_after(&map);
    if new_largest < MIN_LARGEST_FREE {
        return Err(StageError::Bad(format!(
            "does not fit: the new kernel would find only {} MiB in one free piece (needs {} MiB)",
            new_largest >> 20,
            MIN_LARGEST_FREE >> 20
        )));
    }
    let tsc = handover::next_tsc(&bi, time::tsc_hz(), time::source(), time::rate_measured_here());
    let nb = NewBoot {
        image: KernelImage { phys_base: image, phys_size: k.layout.span, virt_base: k.layout.lo, entry: k.layout.entry },
        initrd: initrd.map(|(i, at)| (at, i.size)),
        tables: PageTables {
            pml4_phys: t.pml4(),
            direct_map_base: DIRECT_MAP_BASE,
            direct_map_size: top,
            kernel_virt_base: KERNEL_BASE,
            vmap_base: VMAP_BASE,
        },
        tsc,
        map: &map,
    };
    let bytes = handover::build(&bi, &nb, capacity).map_err(|e| StageError::Bad(format!(
        "the new BootInfo does not fit bitsboot's KEEP block of {capacity} bytes: {e:?}"
    )))?;
    let list_head = st.list.head().ok_or_else(|| StageError::Bad(String::from("the indirection list is empty (a bug)")))?;
    let summary = Summary {
        counter: handover::next_counter(&bi),
        kernel_url: kernel.label(),
        kernel_file_bytes: k.file_bytes,
        kernel_fnv: k.fnv,
        entry: k.layout.entry,
        span: k.layout.span,
        image_phys: image,
        image_fnv,
        image_ro,
        initrd: nb.initrd,
        initrd_fnv: initrd.map_or(0, |i| i.0.fnv),
        initrd_kept: initrd.is_none(),
        table_pages: t.used(),
        bootinfo_bytes: bytes.len(),
        bootinfo_capacity: capacity,
        frames_bytes: st.mem.bytes(),
        new_free,
        new_largest,
        tsc_hz: tsc.calibrated_hz,
    };
    Ok(Staged {
        st,
        kernel_root,
        summary,
        stub_phys: stub,
        root: t.pml4(),
        entry: k.layout.entry,
        stack_top: DIRECT_MAP_BASE + stack + PAGE,
        list_head,
        bootinfo_phys: bi_phys,
        bootinfo: bytes,
        generation,
    })
}

/// The fetched initramfs: its list segment, size and download hash.
#[derive(Clone, Copy)]
struct Initrd {
    seg: usize,
    size: u64,
    fnv: u64,
}

/// Chooses where the stub copies the image and the initramfs (memory free once this kernel stopped, its own image
/// and tables included) and moves staged frames out of the way (`Kimage::place`). Returns where the image goes,
/// and the initramfs with where it goes.
fn place_new_kernel(
    st: &mut Staging,
    old: &[MemDesc],
    release: &[(u64, u64)],
    k: &Kernel,
    initrd: Option<Initrd>,
) -> Result<(u64, Option<(Initrd, u64)>), StageError> {
    // The bridge root the jump runs on cannot move: marked as page tables, it is not free for the destinations.
    let bridge = memmap::frame_marks(st.mem.own(), memtype::BITS_PAGETABLE);
    let free_map = memmap::rebuild(old.iter().copied(), release, &bridge).map_err(|e| StageError::Bad(format!("memory map: {e:?}")))?;
    let image_bytes = st.list.pages(k.seg) * PAGE;
    let mut sizes = alloc::vec![image_bytes];
    sizes.extend(initrd.map(|i| st.list.pages(i.seg) * PAGE));
    let dests = dest::choose(&memmap::free_ranges(&free_map), &sizes).ok_or_else(|| {
        StageError::Bad(format!(
            "does not fit: no range of memory free after the hand-over holds the new kernel's image ({} KiB) and initramfs ({} KiB) side by side",
            image_bytes / 1024,
            sizes.get(1).copied().unwrap_or(0) / 1024
        ))
    })?;
    st.list.place(&mut st.mem, &dests).map_err(|e| list_refused("moving staged frames out of the destinations", e, st))?;
    Ok((dests[0], initrd.map(|i| (i, dests[1]))))
}

/// The new kernel's page tables, written into frames outside every destination; the frames the estimate took
/// beyond what was used go back. Returns the tables and the direct map's top.
fn build_tables(st: &mut Staging, bi: &BootInfo<'_>, old: &[MemDesc], k: &Kernel, image: u64, stub: u64) -> Result<(Tables, u64), StageError> {
    let ram = memmap::ram_ranges(old);
    let fb = bi.framebuffer().filter(|f| f.format != PixelFormat::None && f.phys != 0);
    let fb_span = fb.map_or(0, |f| ((f.phys & 0xFFF) + f.size).next_multiple_of(PAGE));
    let estimate = tables::estimate(&ram, k.layout.span, fb_span);
    let pml4 = take_outside(st, "the page tables")?;
    let mut rest = Vec::with_capacity(estimate as usize);
    for _ in 1..estimate {
        rest.push(take_outside(st, "the page tables")?);
    }
    let mut t = Tables::new(pml4, rest.clone(), hal::cpu::detect().nx);
    let full = |_| StageError::Bad(String::from("the page tables did not fit their estimate (bug)"));
    for s in &k.layout.segs {
        let start = s.vaddr & !(PAGE - 1);
        let span = (s.vaddr + s.memsz).next_multiple_of(PAGE) - start;
        let perm = Perm { write: s.flags & PF_W != 0, exec: s.flags & PF_X != 0, pat1: false };
        t.map_range(start, image + (start - k.layout.lo), span, perm).map_err(full)?;
    }
    let top = t.map_direct(&ram).map_err(full)?;
    if let Some(f) = fb {
        t.map_range(VMAP_BASE, f.phys & !0xFFF, fb_span, Perm { write: true, exec: false, pat1: true }).map_err(full)?;
    }
    t.map_range(stub, stub, PAGE, Perm { write: false, exec: true, pat1: false }).map_err(full)?;
    let tbytes = t.bytes();
    for (i, &f) in t.frames_used().iter().enumerate() {
        st.mem.write(f, &tbytes[i * PAGE as usize..(i + 1) * PAGE as usize]);
    }
    for &f in &rest[t.used() - 1..] {
        st.mem.give_back(f);
    }
    Ok((t, top))
}

/// The last checks before a `Staged` exists: Linux's invariant over everything the stub reads or runs on (KEEP
/// pages included), the staged initramfs against the download, and no physical access refused on the way.
/// Returns the image's hashes as staged: all of it, and its read-only part (R-4).
fn check_staged(st: &Staging, bi: &BootInfo<'_>, bi_phys: u64, capacity: usize, stub: u64, k: &Kernel, initrd: Option<Initrd>) -> Result<(u64, Part), StageError> {
    let mut others: Vec<u64> = st.mem.own().to_vec();
    others.extend((0..(capacity as u64).div_ceil(PAGE)).map(|i| bi_phys + i * PAGE));
    others.push(stub);
    if let Some(c) = bi.crash_page() {
        others.extend((0..c.size.div_ceil(PAGE)).map(|i| (c.phys & !(PAGE - 1)) + i * PAGE));
    }
    st.list.verify(&st.mem, &others).map_err(|o| StageError::Bad(format!("the staged kernel would overwrite itself in the jump ({o:?}): not started (a bug)")))?;
    let image_fnv = st.list.fnv(&st.mem, k.seg, k.layout.span);
    let ro = copycheck::read_only_len(&k.layout);
    let image_ro = Part { bytes: ro, fnv: st.list.fnv(&st.mem, k.seg, ro) };
    if let Some(i) = initrd {
        let staged = st.list.fnv(&st.mem, i.seg, i.size);
        if staged != i.fnv {
            return Err(StageError::Bad(format!("the staged initramfs (fnv {staged:#018x}) is not the download (fnv {:#018x}): not started (a bug)", i.fnv)));
        }
    }
    if let Some((n, first)) = st.mem.faults() {
        return Err(StageError::Bad(format!("{n} physical accesses of the staging failed, the first at {first:#x}: not started (a bug)")));
    }
    Ok((image_fnv, image_ro))
}
