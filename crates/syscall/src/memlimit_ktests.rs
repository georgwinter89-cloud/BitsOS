//! RV-8 ktests (`ab.rlimit.*`): RLIMIT_AS and RLIMIT_DATA as linux-7.3.1/mm/mmap.c `may_expand_vm` and
//! `check_data_rlimit` enforce them, through the real dispatcher on held test processes: mmap, mprotect, mremap
//! (growth and MREMAP_DONTUNMAP), brk, a limit set by prlimit64 of another process, and Valgrind's exception (a
//! soft RLIMIT_DATA of 0 lets the hard one decide), and shared anonymous memory, file mappings and shmat under
//! RLIMIT_AS. All Safe and rerunnable: every process is the test's own.

use crate::ktest_kit::Held;
use crate::sx2_ktests::expect;
use alloc::format;
use alloc::string::String;
use ktest::{TestResult, kassert, ktest};
use uapi::ab::rlimit::{RLIMIT_AS, RLIMIT_DATA, RLIM_INFINITY};
use uapi::ab::sysv::{IPC_PRIVATE, IPC_RMID, NR_SHMAT, NR_SHMCTL, NR_SHMDT, NR_SHMGET};
use uapi::errno::*;
use uapi::nr;

const P: u64 = 4096;
const RW: u64 = 3;
const R: u64 = 1;
const AP: u64 = 0x22;
const AS: u64 = 0x21;
const MAP_PRIVATE: u64 = 0x02;
const MREMAP_MAYMOVE: u64 = 1;
const MREMAP_DONTUNMAP: u64 = 4;

/// prlimit64(pid, resource, &new, NULL) from `h` (0: the caller), with `cur` and `max` written to its scratch.
fn prlimit(h: &mut Held, pid: u32, resource: u32, cur: u64, max: u64) -> i64 {
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&cur.to_le_bytes());
    b[8..].copy_from_slice(&max.to_le_bytes());
    h.put(0x100, &b);
    let new = h.a(0x100);
    h.call(nr::PRLIMIT64, &[pid as u64, resource as u64, new, 0])
}

fn mmap(h: &mut Held, len: u64, prot: u64, flags: u64) -> i64 {
    h.call(nr::MMAP, &[0, len, prot, flags, u64::MAX, 0])
}

/// VmSize and VmData of `h` in pages.
fn vm(h: &Held) -> (u64, u64) {
    (h.p.mm.mem_stats().size, h.p.mm.data_pages())
}

fn address_space() -> TestResult {
    let mut h = Held::new("rlimit-as")?;
    let (size, _) = vm(&h);
    expect("RLIMIT_AS 16 pages above VmSize", prlimit(&mut h, 0, RLIMIT_AS, (size + 16) * P, RLIM_INFINITY), 0)?;
    expect("17 pages", mmap(&mut h, 17 * P, RW, AP), -ENOMEM)?;
    expect("17 pages PROT_NONE count too", mmap(&mut h, 17 * P, 0, AP), -ENOMEM)?;
    let m = mmap(&mut h, 12 * P, RW, AP);
    kassert!(m > 0, "12 pages: {m}");
    let m = m as u64;
    expect("mremap growth past the limit", h.call(nr::MREMAP, &[m, 12 * P, 17 * P, MREMAP_MAYMOVE, 0]), -ENOMEM)?;
    let g = h.call(nr::MREMAP, &[m, 12 * P, 16 * P, MREMAP_MAYMOVE, 0]);
    kassert!(g > 0, "mremap growth to the limit: {g}");
    let m = g as u64;
    expect("shrink", h.call(nr::MREMAP, &[m, 16 * P, 8 * P, 0, 0]), m as i64)?;
    let n = mmap(&mut h, 4 * P, RW, AP);
    kassert!(n > 0, "4 pages more (12 of 16): {n}");
    expect("MREMAP_DONTUNMAP needs the old length again", h.call(nr::MREMAP, &[m, 8 * P, 8 * P, MREMAP_MAYMOVE | MREMAP_DONTUNMAP, 0]), -ENOMEM)?;
    expect("munmap", h.call(nr::MUNMAP, &[n as u64, 4 * P]), 0)?;
    let d = h.call(nr::MREMAP, &[m, 8 * P, 8 * P, MREMAP_MAYMOVE | MREMAP_DONTUNMAP, 0]);
    kassert!(d > 0, "MREMAP_DONTUNMAP with room for the old length: {d}");
    expect("munmap", h.call(nr::MUNMAP, &[m, 8 * P]), 0)?;
    expect("the limit lifted", prlimit(&mut h, 0, RLIMIT_AS, RLIM_INFINITY, RLIM_INFINITY), 0)?;
    kassert!(mmap(&mut h, 17 * P, RW, AP) > 0, "17 pages without the limit");
    other_mappings(&mut h)
}
// proves: RLIMIT_AS refuses mmap, mremap and brk past the limit for a uid-1000 process, shared, memfd and SysV mappings too
ktest!("ab.rlimit.address_space", Safe, address_space);

/// The other ways a program maps memory meet RLIMIT_AS too (each goes through Linux's `do_mmap`): shared
/// anonymous memory, a file (a memfd), a SysV segment (`do_shmat`). 17 pages past the limit are refused, 12 fit.
fn other_mappings(h: &mut Held) -> TestResult {
    let (size, _) = vm(h);
    expect("RLIMIT_AS 16 pages above VmSize", prlimit(h, 0, RLIMIT_AS, (size + 16) * P, RLIM_INFINITY), 0)?;
    h.put(0x200, b"rlimit-as\0");
    let fd = h.call(nr::MEMFD_CREATE, &[h.a(0x200), 0]);
    kassert!(fd >= 0, "memfd_create: {fd}");
    expect("ftruncate", h.call(nr::FTRUNCATE, &[fd as u64, 17 * P]), 0)?;
    let file = |h: &mut Held, pages: u64| h.call(nr::MMAP, &[0, pages * P, RW, MAP_PRIVATE, fd as u64, 0]);
    let seg = |h: &mut Held, pages: u64| -> Result<(i64, i64), String> {
        let id = h.call(NR_SHMGET, &[IPC_PRIVATE as u64, pages * P, 0o600]);
        kassert!(id >= 0, "shmget of {pages} pages: {id}");
        let at = h.call(NR_SHMAT, &[id as u64, 0, 0]);
        expect("IPC_RMID", h.call(NR_SHMCTL, &[id as u64, IPC_RMID as u64, 0]), 0)?;
        Ok((id, at))
    };
    expect("17 pages of shared anonymous memory", mmap(h, 17 * P, RW, AS), -ENOMEM)?;
    expect("17 pages of a file", file(h, 17), -ENOMEM)?;
    expect("shmat of a 17-page segment", seg(h, 17)?.1, -ENOMEM)?;
    let m = mmap(h, 12 * P, RW, AS);
    kassert!(m > 0, "12 pages of shared anonymous memory: {m}");
    expect("munmap", h.call(nr::MUNMAP, &[m as u64, 12 * P]), 0)?;
    let f = file(h, 12);
    kassert!(f > 0, "12 pages of a file: {f}");
    expect("munmap", h.call(nr::MUNMAP, &[f as u64, 12 * P]), 0)?;
    let (_, at) = seg(h, 12)?;
    kassert!(at > 0, "shmat of a 12-page segment: {at}");
    expect("shmdt", h.call(NR_SHMDT, &[at as u64]), 0)?;
    Ok(())
}

fn data() -> TestResult {
    let mut h = Held::new("rlimit-data")?;
    let (_, data) = vm(&h);
    expect("RLIMIT_DATA 8 pages above VmData", prlimit(&mut h, 0, RLIMIT_DATA, (data + 8) * P, RLIM_INFINITY), 0)?;
    expect("9 private writable pages", mmap(&mut h, 9 * P, RW, AP), -ENOMEM)?;
    let ro = mmap(&mut h, 9 * P, R, AP);
    kassert!(ro > 0, "read-only memory is no data: {ro}");
    kassert!(mmap(&mut h, 9 * P, RW, AS) > 0, "shared memory is no data");
    expect("mprotect that makes 9 pages data", h.call(nr::MPROTECT, &[ro as u64, 9 * P, RW]), -ENOMEM)?;
    let w = mmap(&mut h, 8 * P, RW, AP);
    kassert!(w > 0, "8 pages fit: {w}");
    expect("one page more", mmap(&mut h, P, RW, AP), -ENOMEM)?;
    kassert!(vm(&h).1 == data + 8, "VmData {} pages, want {}", vm(&h).1, data + 8);
    // Valgrind's exception: a soft limit of 0 with room under the hard one.
    expect("soft 0, hard 9 pages more", prlimit(&mut h, 0, RLIMIT_DATA, 0, (data + 9) * P), 0)?;
    kassert!(mmap(&mut h, P, RW, AP) > 0, "the hard limit decides for a soft limit of 0");
    expect("and holds", mmap(&mut h, P, RW, AP), -ENOMEM)?;
    Ok(())
}
// proves: RLIMIT_DATA refuses private writable mappings and brk past the limit and leaves other mappings alone
ktest!("ab.rlimit.data", Safe, data);

/// mprotect over two VMAs (R and RX, so they stay two): the first becomes data within RLIMIT_DATA, the second
/// would pass it with the first counted, so mprotect stops there with ENOMEM after changing the first.
fn data_mprotect() -> TestResult {
    let mut h = Held::new("rlimit-data-mprotect")?;
    let (_, data) = vm(&h);
    let a = mmap(&mut h, 10 * P, 0, AP);
    kassert!(a > 0, "a reservation of 10 pages: {a}");
    let a = a as u64;
    expect("R", h.call(nr::MPROTECT, &[a, 5 * P, R]), 0)?;
    expect("RX", h.call(nr::MPROTECT, &[a + 5 * P, 5 * P, R | 4]), 0)?;
    expect("RLIMIT_DATA 8 pages above VmData", prlimit(&mut h, 0, RLIMIT_DATA, (data + 8) * P, RLIM_INFINITY), 0)?;
    expect("both to RW: the second passes the limit", h.call(nr::MPROTECT, &[a, 10 * P, RW]), -ENOMEM)?;
    kassert!(vm(&h).1 == data + 5, "VmData {} pages: only the first changed (want {})", vm(&h).1, data + 5);
    Ok(())
}
ktest!("ab.rlimit.data_mprotect", Safe, data_mprotect);

/// brk: the heap plus the ELF data segment against RLIMIT_DATA (`check_data_rlimit`); a refusal returns the old
/// break, as Linux's brk does.
fn brk() -> TestResult {
    let mut h = Held::new("rlimit-brk")?;
    let start = h.call(nr::BRK, &[0]) as u64;
    let seg = {
        let i = h.p.image_info.lock();
        i.end_data.saturating_sub(i.start_data)
    };
    let (_, data) = vm(&h);
    let lim = (data + 64) * P;
    expect("RLIMIT_DATA", prlimit(&mut h, 0, RLIMIT_DATA, lim, RLIM_INFINITY), 0)?;
    let past = start + lim - seg + 1;
    expect("a break whose heap and data segment pass the limit", h.call(nr::BRK, &[past]), start as i64)?;
    let fits = start + 16 * P;
    expect("a break inside it", h.call(nr::BRK, &[fits]), fits as i64)?;
    expect("the limit lifted", prlimit(&mut h, 0, RLIMIT_DATA, RLIM_INFINITY, RLIM_INFINITY), 0)?;
    let far = start + 128 * P;
    expect("grows again", h.call(nr::BRK, &[far]), far as i64)?;
    Ok(())
}
ktest!("ab.rlimit.brk", Safe, brk);

/// prlimit64 of another process: its next mmap meets the limit the other one set.
fn other_process() -> TestResult {
    let mut a = Held::new("rlimit-target")?;
    let mut b = Held::new("rlimit-setter")?;
    let (size, _) = vm(&a);
    let pid = a.p.pid;
    let r = prlimit(&mut b, pid, RLIMIT_AS, (size + 4) * P, RLIM_INFINITY);
    expect(&format!("prlimit64({pid}, RLIMIT_AS) by a process of the same user"), r, 0)?;
    expect("the target's mmap past it", mmap(&mut a, 5 * P, RW, AP), -ENOMEM)?;
    kassert!(mmap(&mut a, 4 * P, RW, AP) > 0, "the target's mmap inside it");
    let s: String = format!("{:?}", a.p.limits.get(RLIMIT_AS));
    kassert!(s.contains(&format!("{}", (size + 4) * P)), "the target's table: {s}");
    Ok(())
}
ktest!("ab.rlimit.other_process", Safe, other_process);
