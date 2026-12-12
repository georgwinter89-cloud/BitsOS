//! A process's address space (MM-5a, MM-5b): its own PML4 with the kernel half shared, the VMA tree with Linux's
//! `mmap`/`munmap`/`mprotect`/`mremap`/`madvise`/`mincore`/`msync`/`brk` semantics (`linux`), pages filled on the
//! first touch (`Fill::OnFault`, through `handle_user_fault`) or at map time (`Fill::Eager`, for callers that do
//! not route user page faults here), and user copies that fill the pages they touch instead of failing.
//!
//! MM-5b: copy-on-write for fork (`fork.rs`, share counts in `share`), committed memory and the
//! overcommit policy (`commit`, `overcommit`: private writable memory is counted when promised), shared anonymous memory as a nameless
//! tmpfs file (`shm.rs`), device mappings with a fault hook and WC/UC pages (`device`, `devmap.rs`), `madvise`
//! and `mincore` (`advise.rs`), `mremap` (`remap.rs`), per-process numbers (`stats.rs`).
//!
//! Frames: a mapped frame is either the program's own (`Kind::User`: anonymous memory and private copies; after
//! a fork shared read-only with a count in `share`, freed by its last holder), a page-cache frame pinned for a
//! file VMA (`MapBacking::get_page`/`put_page`), or a device's frame (never freed here). File mappings (FS-5): a
//! fault asks the backing for the page-cache frame: MAP_SHARED maps it with the VMA's rights, MAP_PRIVATE maps it
//! read-only and copies it into a private frame on the first write. Removing an entry hands the frame back once
//! the shootdown was confirmed; an unconfirmed one keeps it in `deferred` until the drop. So munmap and close
//! (and unlink) may come in any order.
//!
//! Locking: one sleeping `ksync::Mutex` per address space ("mm.as"; frames and heap are taken under it, and the
//! page cache's `vfs.inode.data`/`vfs.map.pins` and a device's fault hook from the fault path: mm.as is outside
//! them). The user copies hold it while they copy, so a concurrent `munmap` cannot free a frame under a copy.
//! msync's write-back and the creation of a shared anonymous object run without it. Nothing here runs in
//! interrupt context: user faults come back to the process's thread through `UserContext::execute`.
//!
//! TLB (MM-6): `hal::paging::unmap_user`/`protect_user` shoot the old translations down on every CPU that has
//! this root loaded and hand frames and emptied tables back only after every such CPU answered. A CPU that does
//! not answer at all leaves its frames in `deferred` (freed at the drop, after the drop's own shootdown) and an
//! event. The drop makes every CPU that still has the root loaded (lazily) leave it before anything is freed.
//! An unconfirmed `mprotect` downgrade returns success, as on Linux (which waits without a bound instead): the
//! IPI stays pending in the silent CPU's local APIC and flushes before that CPU runs user code again.
//! MM-11: one munmap, madvise or hole punch gathers every VMA's pages into one round (`Zap`, Linux's mmu_gather);
//! munmap frees only page tables no neighbouring VMA shares, madvise and reclaim free none, so most rounds skip
//! the CPUs that hold the root lazily; every shootdown carries its cause (`tlb::stats().by_cause`).

mod advise;
pub(crate) mod counters;
mod devmap;
pub(crate) mod fault;
mod usercopy;
mod fork;
mod guard;
mod huge;
mod map;
pub(crate) mod migrate;
mod mlock;
mod oom;
mod remap;
pub mod rmap;
mod shm;
pub(crate) mod spaces;
mod sysv;
mod stats;

pub use mlock::LockLimit;
pub use stats::{MemStats, PageUsage, PSS_SHIFT};

use counters::{Class, Counters};

use crate::commit;
use crate::linux::{Errno, Space};
use crate::vma::{FileRef, Prot, Vma, VmaKind};
use crate::{share, MmError, MMAP_TOP, PAGE};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::ops::Deref;
use hal::paging::{self, tlb, PageFlags, PageSize, Released};
use ksync::Mutex;
use vfs::mmap::MapBacking;

/// When pages get their frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    /// At map time (and when a range becomes accessible): for callers whose user faults do not reach
    /// `handle_user_fault`. PROT_NONE ranges stay empty. A fork of such a space copies instead of sharing.
    Eager,
    /// On the first touch (`handle_user_fault`, user copies).
    OnFault,
}

pub const MS_ASYNC: u64 = 1;
pub const MS_INVALIDATE: u64 = 2;
pub const MS_SYNC: u64 = 4;

/// The memory-type bits of a 4 KiB leaf (kept when rights change: a device page stays WC/UC).
const CACHE_BITS: u64 = PageFlags::PWT | PageFlags::PCD | PageFlags::PAT_4K;

klog::counter!(DEFERRED_FRAMES, "mm.as.frames_deferred");
klog::counter!(pub(crate) UNCONFIRMED, "mm.as.shootdowns_unconfirmed");
klog::counter!(pub(crate) AS_LEAKED, "mm.as.tables_leaked");
klog::counter!(FRAMES_LOST, "mm.as.frames_lost");
klog::counter!(pub(crate) DEVICE_KEPT, "mm.as.device_backings_kept");

/// A frame or table whose shootdown a CPU did not confirm, freed at the drop.
enum Deferred {
    Frame(u64),
    /// MM-13: a 2 MiB leaf's frame (`huge::release_huge`).
    Huge(u64),
    Table(u64),
    /// A file mapping's page: handed back to its backing (which the entry keeps alive) at the drop.
    FilePage(u64, Arc<dyn MapBacking>),
    /// MM-14: a device mapping's backing whose page a CPU may still reach through an unconfirmed translation:
    /// kept (with the device's frames behind it, e.g. pinned DMA pages) until the space's root is retired.
    Keep(Arc<dyn MapBacking>),
}

/// Who owns the frames of a range that is being unmapped.
#[derive(Clone)]
pub(crate) enum Owner {
    /// The program's own frames (share-counted).
    Anon,
    /// Page-cache frames go back to the backing; a frame it does not know is a private copy (the program's).
    /// The flag: shared anonymous memory (its frames count as RssShmem, a file's as RssFile).
    File(Arc<dyn MapBacking>, bool),
    /// A device's frames: never freed here. The backing (None: only tables are handed back) is kept alive
    /// when a shootdown is not confirmed, so the device's frames cannot be freed under a stale translation.
    Device(Option<Arc<dyn MapBacking>>),
}

/// The file and device parts of a range: (start, end, owner) per VMA, collected before the tree changes.
pub(crate) type Segs = Vec<(u64, u64, Owner)>;

/// MM-11: one mmu_gather of the space (`paging::UserGather`) and the owners of what it holds: tag 0 is the
/// program's own memory, tag i the i-th file or device piece. Ended by `AsCore::zap_end` (one round).
pub(crate) struct Zap {
    gather: paging::UserGather,
    /// MM-13: the cause of the round, also for the splits of huge pages the ranges cut.
    cause: tlb::Cause,
    owners: Vec<Owner>,
    lost_before: u64,
    start: u64,
    end: u64,
}

impl Zap {
    pub(crate) fn begin(a: &AsCore, g: &Inner, cause: tlb::Cause) -> Zap {
        Zap { gather: paging::UserGather::new(a.root, cause), cause, owners: Vec::new(), lost_before: g.lost, start: u64::MAX, end: 0 }
    }

    /// The owner of tag `tag` (`anon`: an `Owner::Anon` of the caller's).
    fn owner<'a>(owners: &'a [Owner], tag: u32, anon: &'a Owner) -> &'a Owner {
        tag.checked_sub(1).and_then(|i| owners.get(i as usize)).unwrap_or(anon)
    }
}

pub(crate) struct Inner {
    pub(crate) space: Space,
    pub(crate) fill: Fill,
    deferred: Vec<Deferred>,
    /// Frames lost because `deferred` had no room (counted, never reused).
    lost: u64,
    /// ktest hook: a fork of this space fails after mapping this many pages in the child (the late-failure path).
    fork_fail_after: Option<u64>,
    /// ktest hook: a fault-around round finds no frame after this many pages (MM-12, memory running out).
    pub(crate) around_fail_after: Option<u64>,
    /// MM-13: one page table per 2 MiB leaf this space maps, for its split (Linux `pgtable_trans_huge_deposit`;
    /// counted in the space's tables). Taken by a split, freed when the leaf goes whole.
    pub(crate) deposit: Vec<u64>,
    /// ktest hook (MM-13): no 2 MiB block for this space's faults.
    pub(crate) huge_fail: bool,
    /// L7-VFS: the guarded pages (MADV_GUARD_INSTALL, `guard.rs`); always inside VMAs.
    pub(crate) guards: guard::Guards,
}

impl Inner {
    fn new(fill: Fill) -> Inner {
        Inner {
            space: Space::new(MMAP_TOP),
            fill,
            deferred: Vec::new(),
            lost: 0,
            fork_fail_after: None,
            around_fail_after: None,
            deposit: Vec::new(),
            huge_fail: false,
            guards: guard::Guards::default(),
        }
    }

    /// Charges `pages` more to the system's commit (`security_vm_enough_memory_mm(mm, pages)`: this space's size
    /// is mode 2's user reserve).
    pub(crate) fn charge(&self, pages: u64) -> Result<(), Errno> {
        if commit::charge(pages, Some(self.space.tree.pages())) { Ok(()) } else { Err(Errno::NoMem) }
    }

    /// After a tree change that was charged `charged` pages beforehand: the system gets back what the space no
    /// longer holds (unmapped accounted VMAs, a charge the change did not use).
    pub(crate) fn settle(&self, before: u64, charged: u64) {
        let after = self.space.committed;
        let expected = before + charged;
        if after < expected {
            commit::uncharge(expected - after);
        } else if after > expected {
            commit::force(after - expected);
        }
    }
}

/// One process's address space. The kernel half is shared with every other root. The state lives in an
/// `Arc<AsCore>` (`Deref`), so device mappings can find the spaces that map them.
pub struct AddressSpace {
    core: Arc<AsCore>,
}

impl Deref for AddressSpace {
    type Target = AsCore;
    fn deref(&self) -> &AsCore {
        &self.core
    }
}

/// The shared part of an `AddressSpace` (every operation is a method here).
pub struct AsCore {
    root: u64,
    inner: Mutex<Inner>,
    me: Weak<AsCore>,
    /// W35 MM-2: this space's id in `spaces` (0: none), in the owner word of every anonymous frame it maps.
    id: u32,
    /// The kept page and table numbers (`counters.rs`; changed under `inner`, read without it).
    ctr: Counters,
    /// MM-tlb2 fixer: whether the last fault on a missing page ended as an anonymous fill; only then does the
    /// next one zero a frame before taking `inner` (a run of file or device faults zeroes nothing in vain).
    anon_hint: core::sync::atomic::AtomicBool,
    /// MM-13: PR_SET_THP_DISABLE (`set_thp_disabled`).
    thp_off: core::sync::atomic::AtomicBool,
    /// GM-2a CR 4: `Space::def_lock.0`, readable without `inner` (`refresh_future_limit`).
    future_lock: core::sync::atomic::AtomicBool,
}

/// The 8 KiB block of a user root: the PML4 and its TLB context (`hal::paging::new_user_root`).
fn alloc_root_block() -> Option<u64> {
    mm_core::alloc_zeroed_block(1, mm_core::Zone::Normal, mm_core::Kind::PageTable)
}

pub(crate) fn page_flags(p: Prot) -> PageFlags {
    // PROT_NONE keeps a page that has a frame present for the kernel only: user access faults, the content
    // stays for a later mprotect.
    if p.accessible() { PageFlags::user(p.write, p.exec) } else { PageFlags(PageFlags::NX) }
}

/// The rights of a frame mapped read-only on purpose (MAP_PRIVATE before its copy, a page shared by fork, a
/// clean page of a file or device that tracks dirty pages).
pub(crate) fn read_only(p: Prot) -> PageFlags {
    if p.accessible() { PageFlags::user(false, p.exec) } else { PageFlags(PageFlags::NX) }
}

/// Must a read-only present page of VMA `v` stay read-only when the VMA becomes writable? Yes for page-cache
/// frames of private mappings and frames another space still shares (their first write copies), and for pages
/// whose writes a file or device tracks (their first write marks them dirty). A program's own frame that only
/// this space maps can simply become writable (Linux `can_change_pte_writable`); `size` is the leaf's (MM-13: a
/// 2 MiB leaf only as a never-split block).
pub(crate) fn keep_read_only(v: &Vma, phys: u64, size: PageSize) -> bool {
    match &v.file {
        Some(f) if f.device.is_some() => true,
        Some(f) if f.shared => f.backing.track_dirty(),
        _ => !huge::own_exclusive(phys, size),
    }
}

fn to_mm(e: Errno) -> MmError {
    match e {
        Errno::NoMem => MmError::NoMemory,
        Errno::Exist => MmError::Exists,
        _ => MmError::Invalid,
    }
}

fn linux_prot(p: Prot) -> u64 {
    p.read as u64 | (p.write as u64) << 1 | (p.exec as u64) << 2
}

pub(crate) fn free_user(phys: u64) {
    // W35 MM-2: the owner word goes with the frame (its next owner never starts a migration's search from it).
    mm_core::reclaim::set_frame_owner(phys, 0);
    if let Some(fa) = mm_core::frames() {
        fa.free(phys, 0, mm_core::Kind::User);
    }
}

/// This space no longer maps the program frame `phys`: freed when no other space shares it.
pub(crate) fn release_user(phys: u64) {
    if share::release(phys) {
        free_user(phys);
    }
}

impl AddressSpace {
    /// A new, empty address space that fills pages at map time (`Fill::Eager`).
    pub fn new() -> Result<Self, MmError> {
        Self::with_fill(Fill::Eager)
    }

    pub fn with_fill(fill: Fill) -> Result<Self, MmError> {
        let root = paging::new_user_root(crate::kernel_root(), &mut alloc_root_block).ok_or(MmError::NoMemory)?;
        Ok(Self::from_inner(root, Inner::new(fill), Counters::default()))
    }

    /// `brk(new)` (also here so it wins over trait methods of the same name on `AddressSpace`).
    pub fn brk(&self, new: u64) -> u64 {
        self.core.brk(new)
    }

    fn from_inner(root: u64, inner: Inner, ctr: Counters) -> Self {
        let core = Arc::new_cyclic(|me| AsCore {
            root,
            inner: Mutex::named("mm.as", inner),
            me: me.clone(),
            id: spaces::add(me),
            ctr,
            anon_hint: core::sync::atomic::AtomicBool::new(true),
            thp_off: core::sync::atomic::AtomicBool::new(false),
            future_lock: core::sync::atomic::AtomicBool::new(false),
        });
        AddressSpace { core }
    }
}

impl AsCore {
    /// Physical address of the PML4.
    pub fn root(&self) -> u64 {
        self.root
    }

    pub fn fill(&self) -> Fill {
        self.inner.lock().fill
    }

    /// Loads this root on the running CPU (it joins the root's CPU mask, `hal::paging::tlb`).
    pub fn activate(&self) {
        paging::activate(self.root);
    }

    /// The CPUs that have this root loaded now (lazily too): the targets of its shootdowns.
    /// MM-11 fixer: this space's shootdown rounds and IPIs so far (munmap, madvise, reclaim, mprotect).
    pub(crate) fn shootdowns(&self) -> (u64, u64) {
        self.ctr.shots()
    }

    pub(crate) fn loaded_on(&self) -> Vec<usize> {
        let mut v = Vec::new();
        paging::tlb::cpus_with(self.root, &mut |c| {
            if v.try_reserve(1).is_ok() {
                v.push(c);
            }
        });
        v
    }

    /// Every VMA, copied: for /proc's maps and tests. A lookup of one address takes `vma_at`, a walk that only
    /// reads `for_each_vma`. MEMCRASH: the list's block is allocated with `mm.as` released (an allocation under it
    /// that has to reclaim keeps every faulting thread of the program waiting), then filled under the lock if the
    /// list still fits (else again with its new length).
    pub fn vmas(&self) -> Vec<Vma> {
        let mut want = self.inner.lock().space.tree.len();
        loop {
            let mut v: Vec<Vma> = Vec::with_capacity(want + 4);
            let g = self.inner.lock();
            let tree = &g.space.tree;
            if tree.len() <= v.capacity() {
                v.extend(tree.iter().cloned());
                return v;
            }
            want = tree.len();
        }
    }

    /// Calls `f` for each VMA in address order, under `mm.as` and without a copy (`f` must not allocate much or
    /// wait: /proc/<pid>/status sums, Linux's VMA iterator under the mmap lock).
    pub fn for_each_vma(&self, f: &mut dyn FnMut(&Vma)) {
        self.inner.lock().space.tree.iter().for_each(f);
    }

    /// The VMA containing `addr`, copied alone (its file reference is a counted handle: nothing is allocated).
    /// MEMCRASH: the futex key and the vDSO's robust-unlock check copied the whole list for this (22 KiB under
    /// `mm.as` on the Mini-PC, 13.11.2026, whose allocation failed); Linux's `get_futex_key` looks the one VMA up.
    pub fn vma_at(&self, addr: u64) -> Option<Vma> {
        self.inner.lock().space.tree.find(addr).cloned()
    }

    /// The current program break.
    pub fn current_brk(&self) -> u64 {
        self.inner.lock().space.brk
    }

    /// Pages that have a frame now (present leaves of the user half, device pages included; kept, no walk).
    /// Ktest seam: used by proc's ktests.
    pub fn resident_pages(&self) -> u64 {
        self.ctr.present()
    }

    /// ktests that map a program frame with `hal::paging` directly: count it as MM's own fill would.
    pub(crate) fn test_count_anon(&self) {
        self.ctr.add(Class::Anon, 1);
    }

    /// A page-table frame for one of this space's entries (counted for VmPTE).
    pub(crate) fn alloc_table(&self) -> Option<u64> {
        let t = mm_core::alloc_table_frame();
        if t.is_some() {
            self.ctr.tables_added(1);
        }
        t
    }

    /// Pages this space holds of the system's commit (its VM_ACCOUNT mappings).
    pub fn committed_pages(&self) -> u64 {
        self.inner.lock().space.committed
    }

    /// ktests only: the next forks of this space fail (ENOMEM) after mapping `pages` pages in the child, so the
    /// clean-up of a fork that fails half-way can be checked. None switches it off.
    #[doc(hidden)]
    pub(crate) fn test_fail_fork_after(&self, pages: Option<u64>) {
        self.inner.lock().fork_fail_after = pages;
    }

    /// ktests only: every fault-around round of this space gets no frame after `pages` pages, as when free
    /// memory ends during the round. None switches it off.
    #[doc(hidden)]
    pub(crate) fn test_fail_around_after(&self, pages: Option<u64>) {
        self.inner.lock().around_fail_after = pages;
    }

    /// Frees an unmapped frame or emptied table whose shootdown was confirmed (a file page goes back to its
    /// backing, a device's frame stays the device's), or queues it for the drop. Never allocates by the size of
    /// the range: only the queue of the unconfirmed case grows (one entry per frame), and a full kernel heap
    /// there counts the frame as lost instead of aborting.
    fn give_back(r: &Released, owner: &Owner, deferred: &mut Vec<Deferred>, lost: &mut u64) {
        if r.confirmed {
            if r.table {
                if let Some(fa) = mm_core::frames() {
                    fa.free(r.phys, 0, mm_core::Kind::PageTable);
                }
                return;
            }
            match owner {
                Owner::Device(_) => {}
                Owner::File(b, _) => {
                    if !b.put_page(r.phys) {
                        release_user(r.phys);
                    }
                }
                Owner::Anon if r.size == PageSize::Size2M => huge::release_huge(r.phys),
                Owner::Anon => release_user(r.phys),
            }
            return;
        }
        if !r.table {
            if let Owner::Device(b) = owner {
                // One keep per backing is enough: the pages of one unmap come in a row, so only the last entry is
                // compared (O(1) per page; a table entry in between only costs one more keep). With the kernel
                // heap full the backing gets a reference that never drops instead (no allocation): its frames are
                // then kept forever, counted as lost, never freed under a translation a CPU may still hold.
                let Some(b) = b else { return };
                if matches!(deferred.last(), Some(Deferred::Keep(k)) if Arc::ptr_eq(k, b)) {
                    return;
                }
                if deferred.try_reserve(1).is_ok() {
                    DEFERRED_FRAMES.inc();
                    deferred.push(Deferred::Keep(b.clone()));
                } else {
                    core::mem::forget(b.clone());
                    DEVICE_KEPT.inc();
                    FRAMES_LOST.inc();
                    *lost += 1;
                }
                return;
            }
        }
        if deferred.try_reserve(1).is_ok() {
            DEFERRED_FRAMES.inc();
            deferred.push(match (r.table, owner) {
                (true, _) => Deferred::Table(r.phys),
                (false, Owner::File(b, _)) => Deferred::FilePage(r.phys, b.clone()),
                (false, _) if r.size == PageSize::Size2M => Deferred::Huge(r.phys),
                (false, _) => Deferred::Frame(r.phys),
            });
        } else {
            FRAMES_LOST.inc();
            *lost += 1;
        }
    }

    /// The file and device VMAs overlapping [start, end), clipped to it (taken before the tree changes).
    pub(crate) fn segments(g: &Inner, start: u64, end: u64) -> Result<Segs, Errno> {
        let mut v: Segs = Vec::new();
        for x in g.space.tree.overlapping(start, end) {
            if let Some(f) = &x.file {
                v.try_reserve(1).map_err(|_| Errno::NoMem)?;
                let owner = if f.device.is_some() { Owner::Device(Some(f.backing.clone())) } else { Owner::File(f.backing.clone(), x.kind == VmaKind::Anonymous) };
                v.push((x.start.max(start), x.end.min(end), owner));
            }
        }
        Ok(v)
    }

    /// Removes the pages of [start, end) and gives their frames and emptied tables back once the shootdown that
    /// covers them is confirmed: one round for the whole range (`Zap`), tables after it. The file and device
    /// segments go first, each with its owner; what is left is the program's own memory. Page tables are freed
    /// only inside `free` (`paging::UserGather::unmap`).
    pub(crate) fn unmap_pages(&self, g: &mut Inner, start: u64, end: u64, segs: &Segs, cause: tlb::Cause, free: (u64, u64)) {
        let mut z = Zap::begin(self, g, cause);
        self.zap_pages(g, &mut z, start, end, segs, free);
        self.zap_end(g, z);
    }

    /// `unmap_pages` into a zap another range may join (madvise over several VMAs).
    pub(crate) fn zap_pages(&self, g: &mut Inner, z: &mut Zap, start: u64, end: u64, segs: &Segs, free: (u64, u64)) {
        for (s, e, o) in segs {
            self.zap(g, z, *s, *e, o, free);
        }
        self.zap(g, z, start, end, &Owner::Anon, free);
    }

    /// What a round hands back: the counters go down as each entry goes (classified before `give_back` may free
    /// the frame), also for the frames of an unconfirmed round that wait in `deferred`: the space no longer maps
    /// them.
    /// MM-13: a 2 MiB leaf counts 512 pages, and its deposited page table goes (never reachable: freed at once).
    fn hand_back(ctr: &Counters, deferred: &mut Vec<Deferred>, deposit: &mut Vec<u64>, lost: &mut u64, r: &Released, owner: &Owner) {
        if r.table {
            ctr.tables_freed(1);
        } else if r.size == PageSize::Size2M {
            ctr.sub(Class::Anon, huge::HUGE_PAGES);
            ctr.huge_sub(1);
            if let Some(t) = deposit.pop() {
                ctr.tables_freed(1);
                if let Some(fa) = mm_core::frames() {
                    fa.free(t, 0, mm_core::Kind::PageTable);
                }
            }
        } else {
            let c = Class::of(r.phys, owner);
            ctr.sub(c, 1);
            if c.cached() {
                share::unmap_file(r.phys);
            }
        }
        Self::give_back(r, owner, deferred, lost)
    }

    /// Takes [start, end) of `owner` into `z`.
    pub(crate) fn zap(&self, g: &mut Inner, z: &mut Zap, start: u64, end: u64, owner: &Owner, free: (u64, u64)) {
        if start >= end {
            return;
        }
        if matches!(owner, Owner::Anon) {
            self.split_edges(g, start, end, z.cause);
        }
        (z.start, z.end) = (z.start.min(start), z.end.max(end));
        let Zap { gather, owners, .. } = z;
        let (d, l, ctr, anon, dep) = (&mut g.deferred, &mut g.lost, &self.ctr, Owner::Anon, &mut g.deposit);
        let tag = match owner {
            Owner::Anon => Some(0),
            _ if owners.try_reserve(1).is_ok() => {
                owners.push(owner.clone());
                Some(owners.len() as u32)
            }
            _ => None,
        };
        let r = match tag {
            Some(tag) => {
                let owners = &*owners;
                gather.unmap(start, end - start, tag, free, &mut |r, t| Self::hand_back(ctr, d, dep, l, &r, Zap::owner(owners, t, &anon)))
            }
            None => {
                // No room for another owner: what is gathered goes in a round now, then this range alone.
                gather.flush(&mut |r, t| Self::hand_back(ctr, d, dep, l, &r, Zap::owner(owners, t, &anon)));
                owners.clear();
                let r = gather.unmap(start, end - start, 1, free, &mut |r, t| Self::hand_back(ctr, d, dep, l, &r, if t == 0 { &anon } else { owner }));
                gather.flush(&mut |r, t| Self::hand_back(ctr, d, dep, l, &r, if t == 0 { &anon } else { owner }));
                r
            }
        };
        if let Err(e) = r {
            klog::event!(Error, "mm", "as.unmap_failed", start = klog::Hex(start), end = klog::Hex(end), error = alloc::format!("{e:?}"));
        }
    }

    /// The zap's last round: frames, then emptied tables, handed back.
    pub(crate) fn zap_end(&self, g: &mut Inner, z: Zap) {
        let Zap { gather, owners, lost_before, start, end, .. } = z;
        let (d, l, ctr, anon, dep) = (&mut g.deferred, &mut g.lost, &self.ctr, Owner::Anon, &mut g.deposit);
        let u = gather.finish(&mut |r, t| Self::hand_back(ctr, d, dep, l, &r, Zap::owner(&owners, t, &anon)));
        ctr.shot(u.shootdowns as u64, u.outcome.ipis as u64);
        if !u.outcome.confirmed() {
            UNCONFIRMED.inc();
            klog::event!(Warn, "mm", "as.shootdown_unconfirmed", root = klog::Hex(self.root), start = klog::Hex(start), end = klog::Hex(end),
                cpus = u.outcome.unanswered, resends = u.outcome.resends, not_ready = u.outcome.not_ready;
                "a CPU did not answer the TLB shootdown: the unmapped frames stay out of use until the address space ends");
        }
        if g.lost > lost_before {
            klog::event!(Warn, "mm", "as.frames_lost", root = klog::Hex(self.root), frames = g.lost - lost_before;
                "no room to queue unmapped frames another CPU may cache: kept out of use");
        }
    }

    /// Removes [start, end) from the tree and its pages, giving the commit back (munmap, MAP_FIXED, mremap).
    /// `cause`: munmap, MAP_FIXED or mremap (`tlb::stats().by_cause`). Page tables go only where no neighbouring
    /// VMA shares them (Linux `free_pgtables`).
    /// The range's guards go with it (Linux's unmap drops the guard markers with the page tables).
    pub(crate) fn remove_range(&self, g: &mut Inner, start: u64, end: u64, cause: tlb::Cause) -> Result<(), Errno> {
        let before = g.space.committed;
        let r = self.unmap_range(g, start, end, cause);
        g.settle(before, 0);
        r
    }

    /// `remove_range` without giving the commit back: the caller settles (MAP_FIXED passes the removed VMAs'
    /// accounted pages to the new mapping, as Linux's `__mmap_setup`). An error changes nothing.
    pub(crate) fn unmap_range(&self, g: &mut Inner, start: u64, end: u64, cause: tlb::Cause) -> Result<(), Errno> {
        let segs = Self::segments(g, start, end)?;
        g.guards.reserve_cut().map_err(|_| Errno::NoMem)?;
        if g.space.commit_munmap(start, end)? {
            let free = g.space.tree.gap_around(start, end);
            self.unmap_pages(g, start, end, &segs, cause, free);
            self.rmap_forget(g, &segs);
        }
        g.guards.remove(start, end);
        Ok(())
    }

    /// msync(start, len, flags) as linux-7.3.1/mm/msync.c:33-109: EINVAL for unknown flags, an unaligned start or
    /// ASYNC|SYNC; the length page-aligned with wrap-around (a length within a page of 2^64 is 0: answer 0);
    /// ENOMEM for a range past 2^64; holes are skipped but answer ENOMEM at the end (at once for
    /// a plain MS_ASYNC); MS_SYNC writes the range of every shared file VMA back (`MapBacking::sync`), after
    /// the space's lock is released. MS_INVALIDATE on a locked VMA is EBUSY (msync.c:85).
    pub fn sys_msync(&self, start: u64, len: u64, flags: u64) -> Result<(), i64> {
        use uapi::errno::{EBUSY, EINVAL, ENOMEM};
        if flags & !(MS_ASYNC | MS_INVALIDATE | MS_SYNC) != 0 || start & (PAGE - 1) != 0 || (flags & MS_ASYNC != 0 && flags & MS_SYNC != 0) {
            return Err(EINVAL);
        }
        // PAGE_ALIGN wraps as on Linux: a length within a page of 2^64 becomes 0 and the call answers 0.
        let len = len.wrapping_add(PAGE - 1) & !(PAGE - 1);
        let end = start.wrapping_add(len);
        if end < start {
            return Err(ENOMEM);
        }
        if end == start {
            return Ok(());
        }
        let mut jobs: Vec<(Arc<dyn MapBacking>, u64, u64)> = Vec::new();
        let mut unmapped_error = 0;
        let mut error;
        {
            let g = self.inner.lock();
            let mut at = start;
            let mut vma = g.space.tree.next_from(at);
            loop {
                error = ENOMEM;
                let Some(v) = vma else { break };
                if at < v.start {
                    if flags == MS_ASYNC {
                        break;
                    }
                    at = v.start;
                    if at >= end {
                        break;
                    }
                    unmapped_error = ENOMEM;
                }
                if flags & MS_INVALIDATE != 0 && v.flags.locked {
                    error = EBUSY;
                    break;
                }
                let fstart = v.pgoff_at(at);
                let fend = v.pgoff_at(end.min(v.end) - 1);
                at = v.end;
                if flags & MS_SYNC != 0
                    && let (Some(f), Some(a), Some(b)) = (&v.file, fstart, fend)
                    && f.shared
                {
                    jobs.try_reserve(1).map_err(|_| ENOMEM)?;
                    jobs.push((f.backing.clone(), a, b));
                }
                if at >= end {
                    error = 0;
                    break;
                }
                vma = g.space.tree.next_from(at);
            }
        }
        for (b, a, z) in jobs {
            b.sync(a, z)?;
        }
        if error != 0 {
            return Err(error);
        }
        if unmapped_error != 0 { Err(unmapped_error) } else { Ok(()) }
    }

}

/// MM-14: what a leaked address space keeps of its device mappings: one reference that never drops on the
/// backing of every device VMA and of every queued keep, so their frames (pinned DMA pages behind a device map)
/// are never freed or retyped while a CPU may still walk the kept tables. Never allocates (an `Arc` count).
/// Returns how many backings it kept.
fn keep_device_backings<'a>(files: impl Iterator<Item = &'a FileRef>, deferred: &[Deferred]) -> u64 {
    let mut kept = 0;
    for f in files.filter(|f| f.device.is_some()) {
        core::mem::forget(f.backing.clone());
        kept += 1;
    }
    for d in deferred {
        if let Deferred::Keep(b) = d {
            core::mem::forget(b.clone());
            kept += 1;
        }
    }
    kept
}

/// Why a dying address space must be kept instead of freed (None: free it). `still_loaded`: this CPU could
/// not leave the root (no kernel root to load); `confirmed`: every other CPU that had it loaded left it.
pub(crate) fn drop_verdict(still_loaded: bool, confirmed: bool) -> Option<&'static str> {
    if still_loaded {
        Some("loaded_root_no_kernel_root")
    } else if !confirmed {
        Some("shootdown_unconfirmed")
    } else {
        None
    }
}

impl Drop for AsCore {
    fn drop(&mut self) {
        let root = self.root;
        // Every CPU that still has the root loaded (this one, or one that keeps it lazily) switches to the kernel
        // root first (MM-6); freeing the tables before that could hand out frames a CPU still walks.
        let o = paging::tlb::leave(root);
        spaces::remove(self.id);
        Self::rmap_drop_of(self as *const AsCore);
        let g = self.inner.get_mut();
        // The program is gone: its charge goes back whatever happens to the frames.
        commit::uncharge(g.space.committed);
        if let Some(why) = drop_verdict(paging::current_root() == root, o.confirmed()) {
            AS_LEAKED.inc();
            // The VMAs and the queue drop after this return: a device backing they hold last would free its frames
            // (and retype them back to WB) under the kept tables, so each gets a reference that never drops.
            let devices = keep_device_backings(g.space.tree.iter().filter_map(|v| v.file.as_ref()), &g.deferred);
            DEVICE_KEPT.add(devices);
            klog::event!(Warn, "mm", "as.drop_leaked", root = klog::Hex(root), reason = why, vmas = g.space.tree.len(), cpus = o.unanswered,
                devices = devices; "address space tables and frames kept out of use instead of freed");
            // The file pages stay pinned by their mappings (whose `Drop` keeps pinned frames out of use), the
            // device frames by the references kept above.
            return;
        }
        let fa = mm_core::frames();
        let tree = &g.space.tree;
        // What the teardown finds, by class and tables, against the kept counters (Linux `check_mm`).
        let (mut found, mut tables) = ([0u64; 4], 0u64);
        paging::teardown_user_half(
            root,
            &mut |va, pa, _fl, size| match {
                if size == PageSize::Size2M {
                    found[Class::Anon as usize] += huge::HUGE_PAGES;
                    huge::release_huge(pa);
                    return;
                }
                let v = tree.find(va);
                found[Class::in_vma(pa, v) as usize] += 1;
                v.and_then(|v| v.file.as_ref())
            } {
                Some(f) if f.device.is_some() => {}
                // A file VMA's page goes back to its backing (its map count first: the backing may free it);
                // anything else (incl. private copies) is the program's.
                Some(f) => {
                    if !mm_core::is_user_frame(pa) {
                        share::unmap_file(pa);
                    }
                    if !f.backing.put_page(pa) {
                        release_user(pa);
                    }
                }
                _ => release_user(pa),
            },
            &mut |t| {
                tables += 1;
                if let Some(fa) = fa {
                    fa.free(t, 0, mm_core::Kind::PageTable);
                }
            },
        );
        for t in g.deposit.drain(..) {
            tables += 1;
            if let Some(fa) = fa {
                fa.free(t, 0, mm_core::Kind::PageTable);
            }
        }
        self.ctr.check_teardown(root, &found, tables);
        paging::retire_user_root(root);
        if let Some(fa) = fa {
            for d in g.deferred.drain(..) {
                match d {
                    Deferred::Frame(p) => release_user(p),
                    Deferred::Huge(p) => huge::release_huge(p),
                    Deferred::Table(p) => fa.free(p, 0, mm_core::Kind::PageTable),
                    Deferred::Keep(_) => {}
                    Deferred::FilePage(p, b) => {
                        if !b.put_page(p) {
                            release_user(p);
                        }
                    }
                }
            }
            fa.free(root, 1, mm_core::Kind::PageTable);
        }
        if g.lost > 0 {
            klog::event!(Warn, "mm", "as.frames_lost_total", root = klog::Hex(root), frames = g.lost; "unmapped frames that could not be queued for freeing");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::drop_verdict;

    #[test]
    fn drop_never_frees_a_root_still_in_use() {
        assert_eq!(drop_verdict(false, true), None);
        assert_eq!(drop_verdict(true, true), Some("loaded_root_no_kernel_root"));
        assert_eq!(drop_verdict(false, false), Some("shootdown_unconfirmed"), "another CPU may still walk it");
        assert_eq!(drop_verdict(true, false), Some("loaded_root_no_kernel_root"));
    }
}
