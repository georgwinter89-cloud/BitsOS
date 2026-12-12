//! ktests of committed memory (MM-5b) under overcommit as Linux 7.3.1: what is charged when in mode 0 and in mode
//! 2, mode 2's limit with every refusal path (no SIGSEGV/SIGBUS afterwards: every promised page can be touched),
//! with tmpfs and shared anonymous memory, its user reserve (QemuOnly: mode 2 holds the whole machine, written
//! through /proc/sys/vm like root writes it), MAP_FIXED's charge before the old mapping goes, V8/Chromium's 70 GB reservation with 32 GB alignment that must not
//! cost memory, and a replay of the Y-NUMBERS pattern. Mode 0's own rules: `overcommit_ktest`.

use crate::linux::{madv, Errno, MAP_ANONYMOUS, MAP_FIXED, MAP_NORESERVE, MAP_PRIVATE, MAP_SHARED};
use crate::overcommit_ktest::Sysctl;
use crate::{commit, AddressSpace, Fill, Prot, VmaKind};
use alloc::format;
use alloc::string::String;
use hal::paging;
use ktest::{kassert, ktest, TestResult};

const P: u64 = 4096;
const R: u64 = 1;
const RW: u64 = 3;
const RX: u64 = 5;
const AP: u64 = MAP_ANONYMOUS | MAP_PRIVATE;
const GB: u64 = 1 << 30;

fn e<T: core::fmt::Debug>(x: T) -> String {
    format!("{x:?}")
}

fn lazy() -> Result<AddressSpace, String> {
    AddressSpace::with_fill(Fill::OnFault).map_err(|x| format!("address space: {x:?}"))
}

fn user() -> u64 {
    mm_core::frames().map_or(0, |f| f.stats().used_by_kind[mm_core::Kind::User as usize])
}

/// What each call charges in mode 0 (Linux `accountable_mapping`, mprotect, brk; MAP_NORESERVE is VM_NORESERVE).
fn accounting() -> TestResult {
    let a = lazy()?;
    let c = || a.committed_pages();
    let m1 = a.sys_mmap(0, 16 * P, RW, AP, 0).map_err(e)?;
    kassert!(c() == 16, "private writable: charged ({})", c());
    let res = a.sys_mmap(0, GB, 0, AP | MAP_NORESERVE, 0).map_err(e)?;
    kassert!(c() == 16, "PROT_NONE reservation: free ({})", c());
    a.sys_mmap(0, 8 * P, RW, AP | MAP_NORESERVE, 0).map_err(e)?;
    kassert!(c() == 16, "MAP_NORESERVE is honoured in mode 0 ({})", c());
    let ro = a.sys_mmap(0, 4 * P, R, AP, 0).map_err(e)?;
    kassert!(c() == 16, "read-only: free ({})", c());
    a.sys_mprotect(ro, 4 * P, RW).map_err(e)?;
    kassert!(c() == 20, "mprotect to writable charges ({})", c());
    a.sys_mprotect(ro, 4 * P, R).map_err(e)?;
    kassert!(c() == 16, "back to read-only before any write gives the charge back, as Linux's mprotect.c:819 ({})", c());
    a.sys_mprotect(ro, 4 * P, RW).map_err(e)?;
    a.write_u64(ro + P, 1).map_err(e)?;
    a.sys_mprotect(ro, 4 * P, R).map_err(e)?;
    kassert!(c() == 20, "after a private page came in, read-only keeps the charge ({})", c());
    a.sys_mprotect(ro, 4 * P, 0).map_err(e)?;
    kassert!(c() == 20, "PROT_NONE keeps it too ({})", c());
    // glibc's guard pages and untouched arena tails: mmap RW, then PROT_NONE before any write.
    let g = a.sys_mmap(0, 16 * P, RW, AP, 0).map_err(e)?;
    kassert!(c() == 36, "16 pages more ({})", c());
    a.sys_mprotect(g, 16 * P, 0).map_err(e)?;
    kassert!(c() == 20, "an untouched mapping made PROT_NONE gives its charge back ({})", c());
    a.sys_munmap(g, 16 * P).map_err(e)?;
    a.sys_munmap(ro, 4 * P).map_err(e)?;
    kassert!(c() == 16, "munmap gives it back ({})", c());
    a.sys_mprotect(res + 64 * P, 4 * P, RW).map_err(e)?;
    kassert!(c() == 16, "a VM_NORESERVE reservation made writable is not charged ({})", c());
    a.init_brk(0x50_0000_0000);
    a.brk(0x50_0000_0000 + 3 * P);
    kassert!(c() == 19, "brk growth ({})", c());
    a.brk(0x50_0000_0000 + P);
    kassert!(c() == 17, "brk shrink ({})", c());
    a.sys_mmap(0, 4 * P, RW, MAP_SHARED | MAP_ANONYMOUS, 0).map_err(e)?;
    kassert!(c() == 17, "shared anonymous memory is charged as its tmpfs object ({})", c());
    a.sys_munmap(m1, 16 * P).map_err(e)?;
    kassert!(c() == 1, "munmap ({})", c());
    a.map_fixed(0x60_0000_0000, 2 * P, Prot::rw(), VmaKind::Stack).map_err(e)?;
    kassert!(c() == 3, "a writable fixed mapping (stack) ({})", c());
    let b = a.fork().map_err(e)?;
    kassert!(b.committed_pages() == 3, "the child is charged the same ({})", b.committed_pages());
    let s = a.mem_stats();
    kassert!(s.committed == 3 && s.size >= GB / P, "stats {s:?}");
    Ok(())
}
ktest!("mm.commit.accounting", Safe, accounting);

/// The same calls in mode 2 (written to /proc/sys/vm/overcommit_memory; QemuOnly: the whole machine is in mode 2
/// meanwhile): MAP_NORESERVE is ignored (mm/mmap.c:563), so it and a reservation made writable are charged.
fn accounting_never() -> TestResult {
    let a = lazy()?;
    let c = || a.committed_pages();
    let _s = Sysctl::never(commit::committed() + (1 << 20))?;
    a.sys_mmap(0, 16 * P, RW, AP, 0).map_err(e)?;
    let res = a.sys_mmap(0, GB, 0, AP | MAP_NORESERVE, 0).map_err(e)?;
    let n = a.sys_mmap(0, 8 * P, RW, AP | MAP_NORESERVE, 0).map_err(e)?;
    kassert!(c() == 24, "MAP_NORESERVE is ignored in mode 2 ({})", c());
    let v = a.vma_at(n).ok_or("no VMA")?;
    kassert!(v.flags.account && !v.flags.noreserve, "VM_ACCOUNT in mode 2: {:?}", v.flags);
    a.sys_mprotect(res + 64 * P, 4 * P, RW).map_err(e)?;
    kassert!(c() == 28, "committing part of a reservation ({})", c());
    Ok(())
}
ktest!("mm.commit.accounting_never", QemuOnly, accounting_never);

/// Mode 2 at its limit (QemuOnly): every way to ask for more is refused with ENOMEM (brk keeps the old break,
/// mprotect changes the VMAs before the refused one, as Linux); nothing promised is lost: every charged page can
/// still be touched (no SIGSEGV/SIGBUS from an empty pool). After mode 0 is back, the same calls pass.
fn refusals() -> TestResult {
    let a = lazy()?;
    let m = a.sys_mmap(0, 6 * P, RW, AP, 0).map_err(e)?;
    let (n, v1) = {
        // 10 more pages fit: Committed_AS + n must stay below the limit.
        let _s = Sysctl::never(commit::committed() + 11)?;
        kassert!(a.sys_mmap(0, 11 * P, RW, AP, 0) == Err(Errno::NoMem), "past the limit");
        kassert!(a.sys_mmap(0, 11 * P, RW, AP | MAP_NORESERVE, 0) == Err(Errno::NoMem), "MAP_NORESERVE does not help in mode 2");
        let n = a.sys_mmap(0, 8 * P, RW, AP, 0).map_err(e)?;
        let res = a.sys_mmap(0, 100 * P, 0, AP, 0).map_err(e)?;
        kassert!(a.committed_pages() == 14, "{}", a.committed_pages());
        // Two VMAs that cannot merge (R and RX); the commit allows one of them.
        let v1 = a.sys_mmap(0x70_0000_0000, 2 * P, R, AP | MAP_FIXED, 0).map_err(e)?;
        a.sys_mmap(v1 + 2 * P, 2 * P, RX, AP | MAP_FIXED, 0).map_err(e)?;
        kassert!(a.sys_mprotect(v1, 4 * P, RW) == Err(Errno::NoMem), "the second VMA does not fit");
        let vm = a.vmas();
        let w = |at: u64| vm.iter().find(|v| v.start <= at && at < v.end).map(|v| v.prot.write);
        kassert!(w(v1) == Some(true) && w(v1 + 2 * P) == Some(false), "the first VMA changed, the second did not");
        kassert!(a.committed_pages() == 16, "{}", a.committed_pages());
        kassert!(a.sys_mprotect(res, P, RW) == Err(Errno::NoMem), "committing a reservation");
        a.init_brk(0x50_0000_0000);
        kassert!(a.brk(0x50_0000_0000 + P) == 0x50_0000_0000, "brk keeps the old break");
        kassert!(a.sys_mremap_by(&crate::limits::Caller::KERNEL, m, 6 * P, 8 * P, 1, 0) == Err(Errno::NoMem), "mremap growth");
        kassert!(a.sys_mmap(0, 4 * P, RW, MAP_SHARED | MAP_ANONYMOUS, 0) == Err(Errno::NoMem), "shared anonymous memory");
        kassert!(a.fork().is_err(), "a fork's child does not fit");
        // Everything promised works.
        for i in 0..6 {
            a.write_u64(m + i * P, i).map_err(e)?;
        }
        for i in 0..8 {
            a.write_u64(n + i * P, i).map_err(e)?;
        }
        a.write_u64(v1, 1).map_err(e)?;
        (n, v1)
    };
    let b = a.fork().map_err(e)?;
    kassert!(b.committed_pages() == 16, "the child's charge in mode 0 ({})", b.committed_pages());
    for i in 0..8 {
        b.write_u64(n + i * P, i + 100).map_err(e)?;
    }
    kassert!(b.read_u64(v1).map_err(e)? == 1 && a.read_u64(n).map_err(e)? == 0, "copy-on-write after the refusals");
    kassert!(a.sys_mmap(0, 11 * P, RW, AP, 0).is_ok(), "mode 0 again");
    Ok(())
}
ktest!("mm.commit.refusals", QemuOnly, refusals);

/// MAP_FIXED over a mapping in mode 2 (QemuOnly), as linux-7.3.1/mm/vma.c:2575-2588 and 2490-2500: the charge
/// comes while the old mapping still stands, for only the pages it did not hold accounted, and a refusal leaves
/// it in place (a JIT committing inside its PROT_NONE reservation keeps the reservation when told ENOMEM).
fn fixed_keeps_old() -> TestResult {
    let a = lazy()?;
    let res = a.sys_mmap(0, 64 * P, 0, AP, 0).map_err(e)?;
    let w = a.sys_mmap(0, 16 * P, RW, AP, 0).map_err(e)?;
    a.write_u64(w, 7).map_err(e)?;
    let _s = Sysctl::never(commit::committed() + 32)?;
    kassert!(a.sys_mmap(res, 64 * P, RW, AP | MAP_FIXED, 0) == Err(Errno::NoMem), "64 pages past the limit");
    let v = a.vma_at(res).ok_or("the reservation is gone")?;
    kassert!(v.start == res && v.end == res + 64 * P && v.prot == Prot::NONE, "the reservation changed: {v:?}");
    kassert!(a.committed_pages() == 16, "a refusal changed the charge ({})", a.committed_pages());
    // Over its own 16 accounted pages there is nothing new to charge: it passes with no room left at all.
    let _full = Sysctl::never(commit::committed() + 1)?;
    kassert!(a.sys_mmap(w, 16 * P, RW, AP | MAP_FIXED, 0) == Ok(w), "MAP_FIXED over its own accounted pages");
    kassert!(a.committed_pages() == 16 && a.read_u64(w).map_err(e)? == 0, "a fresh mapping, charged once ({})", a.committed_pages());
    Ok(())
}
ktest!("mm.commit.fixed_keeps_old", QemuOnly, fixed_keeps_old);

/// Mode 2's limit for the system (QemuOnly): private memory, MAP_NORESERVE and shared anonymous memory get ENOMEM
/// at it, a new tmpfs page ENOSPC (tmpfs files are charged per page like Linux's VM_NORESERVE shmem, so a growing
/// ftruncate is free); a fork's child is charged VMA by VMA; what was promised still works.
fn system_limit() -> TestResult {
    let a = lazy()?;
    let ns = vfs::root_ns();
    // The file exists before the limit drops (its inode and name are charged too).
    let f = if ns.lookup("/tmp").is_ok() { Some(ns.open_flags(b"/tmp/.mm-commit-grow", vfs::abi::O_RDWR | vfs::abi::O_CREAT, 0o600).map_err(e)?) } else { None };
    let r = (|| -> TestResult {
        let _s = Sysctl::never(commit::committed() + 65)?;
        kassert!(a.sys_mmap(0, 65 * P, RW, AP, 0) == Err(Errno::NoMem), "past the system limit");
        let m = a.sys_mmap(0, 64 * P, RW, AP, 0).map_err(e)?;
        kassert!(a.sys_mmap(0, P, RW, AP | MAP_NORESERVE, 0) == Err(Errno::NoMem), "MAP_NORESERVE");
        kassert!(a.sys_mmap(0, GB, 0, AP, 0).is_ok(), "a reservation still costs nothing");
        if let Some(f) = &f {
            let t = f.inode().ok_or("no inode")?.truncate(16 * P);
            kassert!(t.is_ok(), "tmpfs growth by ftruncate is free: {t:?}");
            let w = f.pwrite(0, b"x");
            kassert!(w == Err(uapi::errno::ENOSPC), "a new tmpfs page past the limit: {w:?}");
        }
        kassert!(a.sys_mmap(0, 4 * P, RW, MAP_SHARED | MAP_ANONYMOUS, 0) == Err(Errno::NoMem), "shared anonymous memory");
        for i in 0..64 {
            a.write_u64(m + i * P, i).map_err(e)?;
        }
        // A fork needs 64 more pages: refused, the system's commit unchanged.
        let sys = commit::committed();
        kassert!(a.fork().is_err(), "fork past the system limit");
        kassert!(commit::committed() == sys, "a refused fork kept {} pages charged", commit::committed() as i64 - sys as i64);
        // Room for the child, but the fork fails half-way: the child's charge goes back with it.
        let _room = Sysctl::never(sys + 65)?;
        a.test_fail_fork_after(Some(10));
        let r = a.fork();
        a.test_fail_fork_after(None);
        kassert!(r.is_err(), "the injected failure did not refuse the fork");
        drop(r);
        kassert!(commit::committed() == sys, "a fork that failed half-way kept {} pages charged", commit::committed() as i64 - sys as i64);
        let b = a.fork().map_err(e)?;
        kassert!(commit::committed() == sys + 64, "the child is charged 64 pages");
        drop(b);
        kassert!(commit::committed() == sys, "the child's charge went back");
        Ok(())
    })();
    if f.is_some() {
        drop(f);
        let _ = ns.remove("/tmp/.mm-commit-grow");
    }
    r
}
ktest!("mm.commit.system_limit", QemuOnly, system_limit);

/// Mode 2's user reserve (QemuOnly): a 32nd of the asking space's size, at most `user_reserve_kbytes`, is kept
/// back from the limit (mm/util.c:986).
fn user_reserve() -> TestResult {
    let a = lazy()?;
    a.sys_mmap(0, 3200 * P, 0, AP, 0).map_err(e)?;
    let _s = Sysctl::never(commit::committed() + 100 + 11)?;
    vfs::root_ns().write_file("/proc/sys/vm/user_reserve_kbytes", b"131072", Some(0)).map_err(|x| format!("user_reserve_kbytes: errno {x}"))?;
    kassert!(a.sys_mmap(0, 11 * P, RW, AP, 0) == Err(Errno::NoMem), "the reserve of 3200 / 32 pages is kept back");
    kassert!(a.sys_mmap(0, 10 * P, RW, AP, 0).is_ok(), "below it");
    Ok(())
}
ktest!("mm.commit.user_reserve", QemuOnly, user_reserve);

/// V8/Chromium: reserve 70 GB with 32 GB alignment (map 102 GB PROT_NONE, cut both ends), then commit what the
/// program uses (Y-NUMBERS: ~950 MB; here at most a quarter of the free memory). The reservation costs no frame,
/// no page table and no commit, and being VM_NORESERVE (mode 0) neither does the part made writable; only touched
/// pages cost frames.
fn reserve_70g() -> TestResult {
    const RES: u64 = 70 * GB;
    const ALIGN: u64 = 32 * GB;
    let a = lazy()?;
    let frames0 = user();
    let raw = a.sys_mmap(0, RES + ALIGN, 0, AP | MAP_NORESERVE, 0).map_err(e)?;
    let base = (raw + ALIGN - 1) & !(ALIGN - 1);
    if base > raw {
        a.sys_munmap(raw, base - raw).map_err(e)?;
    }
    a.sys_munmap(base + RES, raw + RES + ALIGN - (base + RES)).map_err(e)?;
    kassert!(base.is_multiple_of(ALIGN), "{base:#x} not 32 GB aligned");
    kassert!(a.committed_pages() == 0 && a.resident_pages() == 0, "the reservation cost {} pages / {} frames", a.committed_pages(), a.resident_pages());
    kassert!(paging::count_user_tables(a.root()) == 0, "page tables for a reservation");
    kassert!(user() == frames0, "frames for a reservation");
    let free = mm_core::frames().map_or(0, |f| f.stats().usable_free_bytes());
    let commit = (950 << 20).min(free / 4) & !(P - 1);
    a.sys_mprotect(base, commit, RW).map_err(e)?;
    kassert!(a.committed_pages() == 0, "VM_NORESERVE made writable: commit {} pages", a.committed_pages());
    a.write_u64(base, 1).map_err(e)?;
    a.write_u64(base + commit - 8, 2).map_err(e)?;
    // MM-13: a touch takes a 2 MiB page where the aligned 2 MiB lies inside the committed part (THP always).
    let leaf = |va: u64| paging::translate_leaf(a.root(), va).map_or(0, |l| l.size.bytes() / P);
    let want = leaf(base) + leaf(base + commit - 8);
    kassert!(want >= 2 && a.resident_pages() == want && user() - frames0 == want * P, "touched pages only: {} resident, {want} expected", a.resident_pages());
    kassert!(a.committed_pages() == 0, "huge pages changed the commit: {} pages", a.committed_pages());
    kassert!(a.read_u64(base + RES - P).is_err(), "the reserve's tail is still PROT_NONE");
    a.sys_munmap(base, RES).map_err(e)?;
    kassert!(a.committed_pages() == 0 && user() == frames0, "all back");
    klog::event!(Info, "mm", "ktest.reserve_70g", base = klog::Hex(base), committed_mb = commit >> 20; "70 GB reserve with 32 GB alignment cost nothing");
    Ok(())
}
ktest!("mm.commit.reserve_70g", Safe, reserve_70g);

/// The Y-NUMBERS pattern (YouTube's TV client on the Mini-PC, YK-PLAN 2): a 70 GB reserve, ~2,250 small commits of 4-20 KB
/// inside it, DONTNEED of many of them (80/s there), decommits; the books stay exact throughout (the reserve is
/// VM_NORESERVE in mode 0, so its commits are not charged, as on Linux).
fn y_numbers() -> TestResult {
    let t0 = time::now_ns();
    let a = lazy()?;
    let frames0 = user();
    let base = a.sys_mmap(0, 70 * GB, 0, AP | MAP_NORESERVE, 0).map_err(e)?;
    let mut charged = 0;
    for i in 0..2250u64 {
        let pages = 1 + i % 5;
        let at = base + i * 8 * P;
        a.sys_mprotect(at, pages * P, RW).map_err(e)?;
        a.write_u64(at, i).map_err(e)?;
        charged += pages;
        if i % 3 == 0 {
            a.sys_madvise(at, pages * P, madv::DONTNEED).map_err(e)?;
            kassert!(a.read_u64(at).map_err(e)? == 0, "DONTNEED reads zero after");
        }
    }
    kassert!(a.committed_pages() == 0 && charged == 6750, "commit {} for {charged} pages made writable in a VM_NORESERVE reserve", a.committed_pages());
    let (t1, vmas) = (time::now_ns(), a.vmas().len());
    // Decommit the way V8 does: MAP_FIXED PROT_NONE over the range (drops pages and charge).
    for i in 0..2250u64 {
        a.sys_mmap(base + i * 8 * P, 8 * P, 0, AP | MAP_FIXED | MAP_NORESERVE, 0).map_err(e)?;
    }
    kassert!(a.committed_pages() == 0 && a.resident_pages() == 0, "after decommit: {} pages, {} resident", a.committed_pages(), a.resident_pages());
    drop(a);
    kassert!(user() == frames0, "{} bytes not back", user().saturating_sub(frames0));
    klog::event!(Info, "mm", "ktest.y_numbers", commits = 2250, vmas = vmas, commit_ms = (t1 - t0) / 1_000_000,
        total_ms = (time::now_ns() - t0) / 1_000_000; "Y-NUMBERS replay (timing is judged on the Mini-PC only)");
    Ok(())
}
ktest!("mm.commit.y_numbers", Safe, y_numbers);
