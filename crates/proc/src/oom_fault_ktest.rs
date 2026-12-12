//! ktests of a user page fault that meets full memory (its own boot, host/tests/mm/83-oom.sh: 1 GiB, 4 CPUs).
//! Overcommit mode 0 promises more than RAM, so a program's write may find no frame: the fault's never-failing
//! allocation reclaims, then asks the OOM killer, which ends the program with the highest badness (its
//! oom_score_adj counts), and the fault goes on (Linux `pagefault_out_of_memory`, mm/oom_kill.c:1180).
//!
//! - `mm.oom.fault_cow`: a program's copy-on-write stores after a fork of its memory, while a hog
//!   (oom_score_adj 1000) holds the rest: the hog is ended, the program finishes with exit 0.
//! - `mm.oom.fault_table`: the same with stores 2 MiB apart (VM_NOHUGEPAGE), so every second frame it takes is a
//!   page table.
//! - `mm.oom.fault_self`: the program that faults is the only one to end: it ends with SIGKILL.
//! - `mm.oom.fault_no_memory`: the answer to a fault that found no frame (`deliver::page_fault` with
//!   `NoMemory`, which the allocator gives only to a thread whose program is being ended or with nothing left to
//!   end): no SIGSEGV; the OOM killer ends the hog and the thread goes back to retry; a thread whose program is
//!   being ended just goes back, where its SIGKILL ends it.

use crate::ktests::{ended, image, need, start};
use crate::oom_ktest::{metric, small_machine};
use crate::{ExitStatus, Process};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use hal::entry::test_programs;
use ktest::{kassert, ktest, TestResult};
use mm::linux::{madv, MAP_ANONYMOUS, MAP_FIXED, MAP_NORESERVE, MAP_PRIVATE};
use uapi::ab::signal::SIGKILL;

const MIB: u64 = 1 << 20;
const BASE: u64 = 0x10_0000_0000;

/// A program that stores one byte at `count` addresses from `base`, `step` apart, then ends with exit 0:
/// `mov rdi, base; mov rcx, count; mov rsi, step; 1: mov byte [rdi], 1; add rdi, rsi; dec rcx; jnz 1b;
/// exit_group(0)`.
fn toucher(base: u64, count: u64, step: u64) -> Vec<u8> {
    let mut c = Vec::new();
    for (op, v) in [(0xbfu8, base), (0xb9, count), (0xbe, step)] {
        c.extend_from_slice(&[0x48, op]);
        c.extend_from_slice(&v.to_le_bytes());
    }
    c.extend_from_slice(&[0xc6, 0x07, 0x01, 0x48, 0x01, 0xf7, 0x48, 0xff, 0xc9, 0x75, 0xf5]);
    c.extend_from_slice(&[0xb8, 0xe7, 0, 0, 0, 0x31, 0xff, 0x0f, 0x05]);
    c
}

/// The hog of these tests: oom_score_adj 1000, all free memory but 48 MiB.
fn hog() -> Result<Arc<Process>, String> {
    Ok(crate::oom_ktest::hog("/ab-ktest/oom-fault-hog", 48 * MIB, Some(1000))?.0)
}

/// Releases `worker` (held before its first instruction) with `hog` holding memory, then checks: the hog was
/// ended by the OOM killer, the worker ran to exit 0 (no SIGSEGV), and the counters saw the never-failing
/// allocations and the kill.
fn run_against_hog(worker: &Arc<Process>, hog: &Arc<Process>, what: &str) -> TestResult {
    let (kills0, nofail0) = (metric("mm.oom.kills"), metric("mm.alloc.nofail_allocs"));
    worker.release();
    let st = ended(worker, 120)?;
    let hst = ended(hog, 30)?;
    let (kills, nofail) = (metric("mm.oom.kills") - kills0, metric("mm.alloc.nofail_allocs") - nofail0);
    klog::event!(Info, "proc", "ktest.oom_fault", test = what, kills = kills, nofail = nofail, retries = metric("mm.oom.fault_retries"));
    kassert!(st == ExitStatus::Exited(0), "{what}: the faulting program ended with {}", st.describe());
    kassert!(hst == ExitStatus::Signaled(SIGKILL), "{what}: the hog ended with {}", hst.describe());
    kassert!(kills >= 1 && nofail >= 1, "{what}: kills {kills}, never-failing allocations {nofail}");
    Ok(())
}

fn fault_cow() -> TestResult {
    small_machine()?;
    const LEN: u64 = 128 * MIB;
    let code = toucher(BASE, LEN / 4096, 4096);
    let (w, _) = start("/ab-ktest/oom-fault-cow", &image(&code, false), &["toucher"], None, true)?;
    w.mm.sys_mmap(BASE, LEN, 3, MAP_ANONYMOUS | MAP_PRIVATE | MAP_FIXED, 0).map_err(|e| format!("mmap: {e:?}"))?;
    for off in (0..LEN).step_by(4096) {
        w.mm.write_u64(BASE + off, off).map_err(|e| format!("write: {e:?}"))?;
    }
    // A copy of its memory: every store of the program is now a copy-on-write fault that needs a frame.
    let copy = w.mm.fork().map_err(|e| format!("fork: {e:?}"))?;
    let h = hog()?;
    run_against_hog(&w, &h, "cow")?;
    kassert!(copy.read_u64(BASE + 8 * 4096).map_err(|e| format!("{e:?}"))? == 8 * 4096, "the copy kept the old contents");
    // The copy's space is not stuck after the storm: it maps and writes.
    let at = copy.sys_mmap(0, 4096, 3, MAP_ANONYMOUS | MAP_PRIVATE, 0).map_err(|e| format!("mmap after: {e:?}"))?;
    copy.write_u64(at, 1).map_err(|e| format!("write after: {e:?}"))?;
    Ok(())
}
// proves: a copy-on-write fault that finds no memory runs the OOM killer, which ends the hog and lets the program go on
ktest!("mm.oom.fault_cow", Run("mm/83-oom"), fault_cow);

fn fault_table() -> TestResult {
    small_machine()?;
    const STEP: u64 = 2 * MIB;
    const COUNT: u64 = 16384;
    let code = toucher(BASE, COUNT, STEP);
    let (w, _) = start("/ab-ktest/oom-fault-table", &image(&code, false), &["toucher"], None, true)?;
    w.mm.sys_mmap(BASE, COUNT * STEP, 3, MAP_ANONYMOUS | MAP_PRIVATE | MAP_FIXED | MAP_NORESERVE, 0).map_err(|e| format!("mmap: {e:?}"))?;
    // No 2 MiB pages and no fault-around: each store takes a page table and one frame.
    w.mm.sys_madvise(BASE, COUNT * STEP, madv::NOHUGEPAGE).map_err(|e| format!("madvise: {e:?}"))?;
    let h = hog()?;
    run_against_hog(&w, &h, "table")
}
// proves: a page-table fault that finds no memory runs the OOM killer, which ends the hog and lets the program go on
ktest!("mm.oom.fault_table", Run("mm/83-oom"), fault_table);

fn fault_no_memory() -> TestResult {
    small_machine()?;
    let sleeper = image(need(test_programs::sleep_exit())?, false);
    let (w, _) = start("/ab-ktest/oom-fault-nomem", &sleeper, &["s"], None, true)?;
    let t = w.threads().into_iter().next().ok_or("the held program has no thread")?;
    let ctx = hal::entry::UserContext::new(0x40_0120, hal::USER_TOP - 4096);
    let h = hog()?;
    let (kills0, retries0) = (metric("mm.oom.kills"), metric("mm.oom.fault_retries"));
    crate::deliver::page_fault(&w, &t, &ctx, 6, BASE, mm::FaultReason::NoMemory);
    kassert!(!t.signal_pending(), "a fault without a frame raised a signal (Linux retries it)");
    let hst = ended(&h, 30)?;
    kassert!(hst == ExitStatus::Signaled(SIGKILL), "the hog ended with {}", hst.describe());
    kassert!(metric("mm.oom.kills") > kills0 && metric("mm.oom.fault_retries") == retries0 + 1, "kills {} retries {}", metric("mm.oom.kills") - kills0, metric("mm.oom.fault_retries") - retries0);
    // Its program is being ended: no OOM kill, no SIGSEGV over the SIGKILL.
    w.kill(SIGKILL);
    let kills1 = metric("mm.oom.kills");
    crate::deliver::page_fault(&w, &t, &ctx, 6, BASE, mm::FaultReason::NoMemory);
    kassert!(metric("mm.oom.kills") == kills1, "a dying thread's fault asked the killer");
    w.release();
    let st = ended(&w, 30)?;
    kassert!(st == ExitStatus::Signaled(SIGKILL), "the program ended with {}", st.describe());
    Ok(())
}
// proves: a fault that finds no frame and no victim ends the faulting program with SIGKILL
ktest!("mm.oom.fault_no_memory", Run("mm/83-oom"), fault_no_memory);

fn fault_self() -> TestResult {
    small_machine()?;
    const LEN: u64 = 2 << 30;
    let code = toucher(BASE, LEN / 4096, 4096);
    let (w, _) = start("/ab-ktest/oom-fault-self", &image(&code, false), &["toucher"], None, true)?;
    // Twice the RAM, MAP_NORESERVE (one request larger than RAM is refused in mode 0 otherwise).
    w.mm.sys_mmap(BASE, LEN, 3, MAP_ANONYMOUS | MAP_PRIVATE | MAP_FIXED | MAP_NORESERVE, 0).map_err(|e| format!("mmap: {e:?}"))?;
    w.set_oom_score_adj(1000, true).map_err(|e| format!("oom_score_adj: {e:?}"))?;
    let kills0 = metric("mm.oom.kills");
    w.release();
    let st = ended(&w, 120)?;
    kassert!(st == ExitStatus::Signaled(SIGKILL), "the program that ran out of memory ended with {}", st.describe());
    kassert!(metric("mm.oom.kills") > kills0, "the OOM killer did not end it");
    Ok(())
}
// proves: the program that faults past all memory is the one the OOM killer ends, with SIGKILL
ktest!("mm.oom.fault_self", Run("mm/83-oom"), fault_self);
