//! ktests of overcommit as Linux 7.3.1 (`overcommit`, `commit`; DECISIONS 01.12.2026 "R2 is lifted"): mode 0's
//! rule (only a single request larger than RAM is refused, `Committed_AS` still counted), MAP_NORESERVE honoured
//! (VM_NORESERVE: never charged, also when mprotect makes it writable), a fork held VMA by VMA, mode 1. The
//! sysctls are written where root writes them, `/proc/sys/vm` (`Sysctl`, also used by the mode 2 ktests here, in
//! proc and in syscall; ktest builds only).

use crate::linux::{Errno, MAP_ANONYMOUS, MAP_NORESERVE, MAP_PRIVATE, MAP_SHARED};
use crate::{commit, AddressSpace, Fill};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ktest::{kassert, ktest, TestResult};

const P: u64 = 4096;
const RW: u64 = 3;
const RWX: u64 = 7;
const AP: u64 = MAP_ANONYMOUS | MAP_PRIVATE;
const VM: &str = "/proc/sys/vm";

fn e<T: core::fmt::Debug>(x: T) -> String {
    format!("{x:?}")
}

fn read(knob: &str) -> Result<String, String> {
    let b = vfs::root_ns().read_file(&format!("{VM}/{knob}"), 64).map_err(|x| format!("{VM}/{knob}: errno {x}"))?;
    Ok(String::from_utf8_lossy(&b).trim().into())
}

fn write(knob: &str, v: &str) -> Result<(), String> {
    vfs::root_ns().write_file(&format!("{VM}/{knob}"), v.as_bytes(), Some(0)).map(|_| ()).map_err(|x| format!("{VM}/{knob} = {v}: errno {x}"))
}

/// The overcommit sysctls as they were, written back by `drop` (the ratio last: it zeroes kbytes, and a kbytes
/// that was set is written after it).
pub struct Sysctl {
    old: Vec<(&'static str, String)>,
}

impl Sysctl {
    /// Saves every knob, then writes `mode` (and nothing else).
    pub fn mode(mode: u64) -> Result<Sysctl, String> {
        let mut old = Vec::new();
        for k in ["user_reserve_kbytes", "admin_reserve_kbytes", "overcommit_ratio", "overcommit_kbytes", "overcommit_memory"] {
            old.push((k, read(k)?));
        }
        let s = Sysctl { old };
        write("overcommit_memory", &format!("{mode}"))?;
        Ok(s)
    }

    /// Mode 2 with `CommitLimit` = `pages` (overcommit_kbytes) and no user reserve, so a charge of n pages
    /// passes while `Committed_AS + n < pages` (the ktests run in kernel threads: CAP_SYS_ADMIN, no admin
    /// reserve). QemuOnly callers: every program of the machine is held to it meanwhile.
    pub fn never(pages: u64) -> Result<Sysctl, String> {
        let s = Sysctl::mode(2)?;
        write("user_reserve_kbytes", "0")?;
        write("overcommit_kbytes", &format!("{}", pages * 4))?;
        Ok(s)
    }
}

impl Drop for Sysctl {
    fn drop(&mut self) {
        for (k, v) in &self.old {
            if k == &"overcommit_kbytes" && v == "0" {
                continue;
            }
            if let Err(x) = write(k, v) {
                klog::event!(Error, "mm", "ktest.sysctl_not_restored", knob = *k, error = x);
            }
        }
    }
}

fn lazy() -> Result<AddressSpace, String> {
    AddressSpace::with_fill(Fill::OnFault).map_err(|x| format!("address space: {x:?}"))
}

fn ram_pages() -> u64 {
    mm_core::frames().map_or(0, |f| f.stats().total_bytes / P)
}

/// Mode 0 (the default): Linux's defaults in the files, MAP_NORESERVE honoured (no charge, `nr`), a single request
/// larger than RAM refused unless it costs no commit, everything else granted and counted in Committed_AS.
fn guess() -> TestResult {
    kassert!(read("overcommit_memory")? == "0" && read("overcommit_ratio")? == "50" && read("overcommit_kbytes")? == "0", "Linux's defaults");
    kassert!(commit::limit() == ram_pages() / 2, "CommitLimit {} is half of RAM {}", commit::limit(), ram_pages());
    let a = lazy()?;
    let c = || a.committed_pages();
    let ram = ram_pages();
    let sys = commit::committed();
    let n = a.sys_mmap(0, 8 * P, RW, AP | MAP_NORESERVE, 0).map_err(e)?;
    kassert!(c() == 0, "MAP_NORESERVE is not charged in mode 0 ({})", c());
    let v = a.vma_at(n).ok_or("no VMA")?;
    kassert!(v.flags.noreserve && !v.flags.account, "VM_NORESERVE, not VM_ACCOUNT: {:?}", v.flags);
    let res = a.sys_mmap(0, 1 << 40, 0, AP | MAP_NORESERVE, 0).map_err(e)?;
    a.sys_mprotect(res, 64 * P, RW).map_err(e)?;
    kassert!(c() == 0, "a VM_NORESERVE reservation made writable stays uncharged ({})", c());
    a.write_u64(res, 7).map_err(e)?;
    let tib = a.sys_mmap(0, 1 << 40, RW, AP | MAP_NORESERVE, 0).map_err(e)?;
    kassert!(c() == 0, "1 TiB MAP_NORESERVE ({})", c());
    a.sys_munmap(tib, 1 << 40).map_err(e)?;
    let past = (ram + 1) * P;
    kassert!(a.sys_mmap(0, past, RW, AP, 0) == Err(Errno::NoMem), "one request larger than RAM");
    kassert!(a.sys_mmap(0, past, 0, AP, 0).is_ok(), "the same as a reservation costs nothing");
    let m = a.sys_mmap(0, 16 * P, RW, AP, 0).map_err(e)?;
    kassert!(c() == 16 && commit::committed() >= sys + 16, "Committed_AS counts in mode 0: space {} system {} -> {}", c(), sys, commit::committed());
    a.sys_munmap(m, 16 * P).map_err(e)?;
    kassert!(c() == 0, "munmap gives it back ({})", c());
    Ok(())
}
ktest!("mm.commit.guess", Safe, guess);

/// V8's pattern that R2 refused (Brave's error code 4): 512 MiB writable code ranges, more of them than RAM holds,
/// all granted in mode 0; Committed_AS goes past RAM; untouched, they cost no frame.
fn code_ranges() -> TestResult {
    const RANGE: u64 = 512 << 20;
    let a = lazy()?;
    let ram = ram_pages() * P;
    let n = ram / RANGE + 2;
    let sys = commit::committed();
    let frames0 = a.resident_pages();
    let mut got = Vec::new();
    for i in 0..n {
        got.push(a.sys_mmap(0, RANGE, RWX, AP, 0).map_err(|x| format!("range {i} of {n}: {x:?}"))?);
    }
    let held = commit::committed() - sys;
    kassert!(held >= n * RANGE / P && held * P > ram, "Committed_AS grew by {} MiB for {n} ranges, RAM {} MiB", held * P >> 20, ram >> 20);
    kassert!(a.resident_pages() == frames0, "untouched ranges took frames");
    for at in got {
        a.sys_munmap(at, RANGE).map_err(e)?;
    }
    kassert!(a.committed_pages() == 0, "{} pages left", a.committed_pages());
    Ok(())
}
ktest!("mm.commit.code_ranges", Safe, code_ranges);

/// A fork's child is charged VMA by VMA (kernel/fork.c `dup_mmap`): two writable mappings of 60 % of RAM each
/// (different rights, so they stay two VMAs, as on Linux) sum past RAM, and mode 0 still lets the fork through.
fn fork_by_vma() -> TestResult {
    let a = lazy()?;
    let big = (ram_pages() * 6 / 10) * P;
    a.sys_mmap(0, big, RW, AP, 0).map_err(e)?;
    a.sys_mmap(0, big, RWX, AP, 0).map_err(e)?;
    kassert!(a.vmas().iter().filter(|v| v.flags.account).count() == 2, "two accounted VMAs: {:?}", a.vmas());
    let sys = commit::committed();
    let b = a.fork().map_err(|x| format!("fork of 120 % of RAM in two VMAs: {x:?}"))?;
    kassert!(b.committed_pages() == 2 * big / P && commit::committed() == sys + 2 * big / P, "child {} system {} -> {}", b.committed_pages(), sys, commit::committed());
    drop(b);
    kassert!(commit::committed() == sys, "the child's charge went back");
    Ok(())
}
ktest!("mm.commit.fork_by_vma", Safe, fork_by_vma);

/// Mode 1 (OVERCOMMIT_ALWAYS) refuses nothing, not even a request larger than RAM; still counted.
fn always() -> TestResult {
    let a = lazy()?;
    let past = (ram_pages() + 1) * P;
    let r = {
        let _s = Sysctl::mode(1)?;
        kassert!(read("overcommit_memory")? == "1", "mode 1 written");
        a.sys_mmap(0, past, RW, AP, 0)
    };
    kassert!(read("overcommit_memory")? == "0", "mode 0 put back");
    let at = r.map_err(|x| format!("mode 1 refused {past} bytes: {x:?}"))?;
    kassert!(a.committed_pages() == past / P, "counted in mode 1 too ({})", a.committed_pages());
    a.sys_munmap(at, past).map_err(e)?;
    Ok(())
}
ktest!("mm.commit.always", Safe, always);

/// Shared anonymous memory (QemuOnly: Committed_AS is read exactly): its object is charged by size at creation
/// (`shmem_acct_size`), with MAP_NORESERVE in mode 0 page by page as written; in mode 2 MAP_NORESERVE is ignored.
/// Each object's inode also adds its metadata (`pool::INODE_BYTES`), at most one page. The object lives on the
/// kernel's own tmpfs, which no mount size bounds: 60 % of RAM is granted (half of RAM would be a mount's size).
fn shared_noreserve() -> TestResult {
    const SA: u64 = MAP_SHARED | MAP_ANONYMOUS;
    let a = lazy()?;
    let grew = |from: u64| commit::committed().wrapping_sub(from);
    let sys = commit::committed();
    let s = a.sys_mmap(0, 64 * P, RW, SA, 0).map_err(e)?;
    let d0 = grew(sys);
    kassert!(d0 == 64 || d0 == 65, "64 shared pages: Committed_AS grew by {d0}");
    let before = commit::committed();
    let n = a.sys_mmap(0, 64 * P, RW, SA | MAP_NORESERVE, 0).map_err(e)?;
    let d1 = grew(before);
    kassert!(d1 <= 1, "MAP_NORESERVE: nothing but metadata at creation ({d1})");
    let before = commit::committed();
    a.write_u64(n + 5 * P, 1).map_err(e)?;
    kassert!(grew(before) == 1, "one written page is charged: {}", grew(before));
    a.sys_munmap(n, 64 * P).map_err(e)?;
    a.sys_munmap(s, 64 * P).map_err(e)?;
    kassert!(commit::committed() <= sys + 1, "the objects went back: {} over {sys}", grew(sys));
    {
        let _s = Sysctl::never(commit::committed() + (1 << 20))?;
        let before = commit::committed();
        let m = a.sys_mmap(0, 64 * P, RW, SA | MAP_NORESERVE, 0).map_err(e)?;
        let d = grew(before);
        kassert!(d == 64 || d == 65, "mode 2 charges MAP_NORESERVE shared memory by size: {d}");
        a.sys_munmap(m, 64 * P).map_err(e)?;
    }
    let big = (ram_pages() * 6 / 10) * P;
    let m = a.sys_mmap(0, big, RW, SA, 0).map_err(|x| format!("60 % of RAM shared: {x:?}"))?;
    a.sys_munmap(m, big).map_err(e)?;
    Ok(())
}
ktest!("mm.commit.shared_noreserve", QemuOnly, shared_noreserve);
