//! Committed memory (MM-5b, Linux `vm_committed_as`, `Committed_AS` and `CommitLimit` in /proc/meminfo): memory a
//! program may write is counted when it is promised, and the overcommit policy (`overcommit`, Linux 7.3.1's
//! `__vm_enough_memory`) decides whether the promise is given. In the default mode 0 only a single request larger
//! than RAM is refused; when RAM really runs out, the OOM killer picks a program (`mm_core::oom`).
//!
//! What is counted, as Linux's `accountable_mapping` (linux-7.3.1/mm/vma.c, VM_ACCOUNT): every private writable
//! mapping without VM_NORESERVE at `mmap` (anonymous or a file's private copy; MAP_NORESERVE gives VM_NORESERVE
//! outside mode 2, mm/mmap.c:563), a private mapping that `mprotect` makes writable for the first time
//! (mm/mprotect.c:811), `brk` growth, `mremap` growth, every accounted VMA again for a fork's child (kernel/fork.c
//! `dup_mmap`), and tmpfs/`/dev/shm` pages through FS-5's pool (`vfs::pool::set_commit`): a file's pages when they
//! are allocated (as Linux's VM_NORESERVE shmem files), shared anonymous memory's object by its size at creation
//! unless it is VM_NORESERVE. A charge stays until the mapping goes; an `mprotect` that takes write away gives it
//! back only for an anonymous VMA no private page has come into yet (mm/mprotect.c:819, `VmaFlags::anon_vma`).
//!
//! All counters are atomics; nothing here sleeps or allocates, so charging may happen under any MM lock.

use crate::overcommit::{self, NEVER};
use core::sync::atomic::{AtomicU64, Ordering};

pub const PAGE: u64 = 4096;

/// A committed-pages counter (the system's is `GLOBAL`; DmaPages keeps its pinned share in one too).
pub struct Budget {
    committed: AtomicU64,
}

impl Budget {
    pub const fn new() -> Budget {
        Budget { committed: AtomicU64::new(0) }
    }

    pub fn committed(&self) -> u64 {
        self.committed.load(Ordering::Relaxed)
    }

    /// Adds `n` pages if the total stays at or below `limit` (all or nothing).
    pub fn charge(&self, n: u64, limit: u64) -> bool {
        self.committed.try_update(Ordering::AcqRel, Ordering::Relaxed, |c| c.checked_add(n).filter(|&a| a <= limit)).is_ok()
    }

    /// Adds `n` pages whatever the limit; returns the total after (Linux `vm_acct_memory`).
    pub fn force(&self, n: u64) -> u64 {
        self.committed.fetch_add(n, Ordering::AcqRel).saturating_add(n)
    }

    /// Gives `n` pages back. False: more than was charged (a bookkeeping bug; the counter stops at 0).
    pub fn uncharge(&self, n: u64) -> bool {
        let r = self.committed.try_update(Ordering::AcqRel, Ordering::Relaxed, |c| Some(c.saturating_sub(n)));
        r.is_ok_and(|before| before >= n)
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self::new()
    }
}

static GLOBAL: Budget = Budget::new();
/// RAM in pages as last measured (0: not measured yet; Linux `totalram_pages`).
static RAM: AtomicU64 = AtomicU64::new(0);

klog::counter!(REFUSED, "mm.commit.refused");
klog::counter!(UNDERFLOWS, "mm.commit.underflows");
klog::counter!(UNPLANNED, "mm.commit.unplanned");
/// The size of the last refused request and the total then (for the report).
static LAST_REFUSED: AtomicU64 = AtomicU64::new(0);
static REPORTED: AtomicU64 = AtomicU64::new(0);

fn measure() -> u64 {
    let total = mm_core::frames().map_or(0, |f| f.stats().total_bytes / PAGE);
    // No frame allocator (host tests): RAM is unknown, nothing is refused for its size.
    let ram = if total == 0 { u64::MAX } else { total };
    RAM.store(ram, Ordering::Relaxed);
    ram
}

fn ram() -> u64 {
    match RAM.load(Ordering::Relaxed) {
        0 => measure(),
        r => r,
    }
}

/// `CommitLimit` in pages (Linux `vm_commit_limit`, shown in every mode, binding in mode 2), from RAM measured now.
pub fn limit() -> u64 {
    overcommit::knobs().commit_limit(measure())
}

/// Pages committed system-wide (Linux `Committed_AS`).
pub fn committed() -> u64 {
    GLOBAL.committed()
}

/// Linux `__vm_enough_memory(mm, n, cap_sys_admin)`: counts `n` pages, then the policy decides; a refusal gives
/// them back. `total_vm`: the asking address space's size in pages (mode 2's user reserve; None for tmpfs pages,
/// whose space is not known here). A refusal measures RAM once more first: the managed memory grows after boot
/// (the released initramfs), so a cached size can only be too small.
pub fn charge(n: u64, total_vm: Option<u64>) -> bool {
    if n == 0 {
        return true;
    }
    let after = GLOBAL.force(n);
    let k = overcommit::knobs();
    // Only mode 2 asks for the capability (Linux's `cap_vm_enough_memory` asks always; the answer matters only there).
    let admin = k.mode != NEVER || crate::limits::current_admin();
    if k.allows(n, after, ram(), total_vm, admin) || k.allows(n, after, measure(), total_vm, admin) {
        return true;
    }
    uncharge(n);
    REFUSED.inc();
    LAST_REFUSED.store(n, Ordering::Relaxed);
    false
}

/// Pages a change took beyond what was charged for it (a bookkeeping bug): added to the total anyway, so the
/// later uncharge does not underflow, and counted.
pub fn force(n: u64) {
    GLOBAL.force(n);
    UNPLANNED.inc();
}

pub fn uncharge(n: u64) {
    if n > 0 && !GLOBAL.uncharge(n) {
        UNDERFLOWS.inc();
    }
}

/// tmpfs and `/dev/shm` pages are charged here once installed (FS-5 change request 4), as Linux's
/// `shmem_acct_blocks` and `shmem_acct_size` call `security_vm_enough_memory_mm`. Linux has no other system-wide
/// bound for tmpfs; each mount's own size (half of RAM by default) is vfs's.
struct TmpfsCommit;

impl vfs::pool::Commit for TmpfsCommit {
    fn charge(&self, n: u64) -> bool {
        charge(n, None)
    }
    fn uncharge(&self, n: u64) {
        uncharge(n)
    }
}

static TMPFS: TmpfsCommit = TmpfsCommit;

/// Core initcall (before `vfs::init` copies the initramfs into tmpfs): tmpfs charges become part of the system's
/// commit. Whatever the built-in pool already holds is taken over first.
fn install() -> Result<(), &'static str> {
    GLOBAL.force(vfs::pool::system_used());
    vfs::pool::set_commit(&TMPFS);
    let k = overcommit::knobs();
    klog::event!(Info, "mm", "commit.ready", mode = k.mode, limit_pages = limit(), committed_pages = committed(), ram_pages = ram();
        "committed memory is counted (Committed_AS); overcommit as Linux, mode 0 by default");
    Ok(())
}
kreg::initcall!(kreg::Level::Core, "mm.commit", install);

/// From the `mm.report` thread: one event per period in which a charge was refused.
pub(crate) fn report() {
    let n = REFUSED.get();
    let seen = REPORTED.swap(n, Ordering::Relaxed);
    if n > seen {
        klog::event!(Warn, "mm", "commit.refused", refusals = n - seen, last_pages = LAST_REFUSED.load(Ordering::Relaxed),
            committed_pages = committed(), limit_pages = limit(), mode = overcommit::mode();
            "memory requests answered ENOMEM by the overcommit policy (vm.overcommit_memory)");
    }
    if UNDERFLOWS.get() > 0 && !REPORTED_UNDERFLOW.swap(true, Ordering::Relaxed) {
        klog::event!(Error, "mm", "commit.underflow", count = UNDERFLOWS.get(); "more commit given back than charged (bug)");
    }
}
static REPORTED_UNDERFLOW: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_all_or_nothing() {
        let b = Budget::new();
        assert!(b.charge(10, 15));
        assert!(!b.charge(6, 15), "over the limit: nothing taken");
        assert_eq!(b.committed(), 10);
        assert!(b.charge(5, 15));
        assert!(b.uncharge(15));
        assert!(!b.uncharge(1), "underflow is reported");
        assert_eq!(b.committed(), 0);
        assert_eq!(b.force(7), 7);
        assert!(!b.charge(u64::MAX, u64::MAX) || b.uncharge(u64::MAX));
    }
}
