//! RV-8 ktests (Safe, rerunnable), with held processes (`ab6_ktests::T`): RLIMIT_FSIZE's SIGXFSZ (pending when
//! blocked, the end by its default action otherwise) and RLIMIT_NPROC's mark at setuid that makes the next execve
//! EAGAIN while the uid is over the limit, and that a fork takes the creator's mark while the child keeps a copy,
//! as Linux 7.3.1 (PF_NPROC_EXCEEDED). The write paths' clipping is the
//! vfs host tests' (`fsize_tests`); RLIMIT_CPU needs a program that spends CPU time: the ABI case abi-rlimits.

use crate::ab6_ktests::T;
use crate::sx2_ktests::expect;
use ktest::{TestResult, kassert, ktest};
use uapi::ab::rlimit::{RLIM_INFINITY, RLIMIT_FSIZE, RLIMIT_NPROC};
use uapi::ab::signal::SIGXFSZ;
use uapi::errno::*;
use uapi::nr;

const SEC: u64 = 1_000_000_000;
const AT_FDCWD: u64 = -100i64 as u64;
const O_RDWR: u64 = 2;
const O_CREAT: u64 = 0o100;
const SIG_BLOCK: u64 = 0;

/// A struct rlimit.
fn rlimit(cur: u64, max: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&cur.to_le_bytes());
    b[8..].copy_from_slice(&max.to_le_bytes());
    b
}

fn set_limit(t: &mut T, resource: u32, cur: u64, max: u64) -> i64 {
    t.put(0x700, &rlimit(cur, max));
    t.call(nr::PRLIMIT64, &[0, resource as u64, t.a(0x700), 0])
}

/// A file of its own in /tmp, open for writing.
fn file(t: &mut T, tag: &str) -> Result<(u64, alloc::string::String), alloc::string::String> {
    let path = alloc::format!("/tmp/rlimit-ktest-{tag}-{}", t.p.pid);
    let mut z = path.clone().into_bytes();
    z.push(0);
    t.put(0x100, &z);
    let fd = t.call(nr::OPENAT, &[AT_FDCWD, t.a(0x100), O_RDWR | O_CREAT, 0o600]);
    kassert!(fd >= 0, "open {path}: {fd}");
    Ok((fd as u64, path))
}

// proves: a write past RLIMIT_FSIZE is cut at the limit and the next one gets EFBIG with SIGXFSZ, as Linux
ktest!("ab.rlimit.fsize_signal", Safe, fsize_signal);
fn fsize_signal() -> TestResult {
    let mut t = T::new("rlimit-fsize")?;
    let (fd, path) = file(&mut t, "a")?;
    let r = (|| -> TestResult {
        expect("setrlimit FSIZE 10", set_limit(&mut t, RLIMIT_FSIZE, 10, RLIM_INFINITY), 0)?;
        t.put(0x800, &1u64.wrapping_shl(SIGXFSZ - 1).to_le_bytes());
        expect("block SIGXFSZ", t.call(nr::RT_SIGPROCMASK, &[SIG_BLOCK, t.a(0x800), 0, 8]), 0)?;
        t.put(0x200, b"0123456789abcdef");
        expect("write across the limit", t.call(nr::WRITE, &[fd, t.a(0x200), 16]), 10)?;
        expect("write at the limit", t.call(nr::WRITE, &[fd, t.a(0x200), 1]), -EFBIG)?;
        expect("rt_sigpending", t.call(nr::RT_SIGPENDING, &[t.a(0x900), 8]), 0)?;
        let pending = u64::from_le_bytes(t.get(0x900, 8).try_into().unwrap_or([0; 8]));
        kassert!(pending & 1 << (SIGXFSZ - 1) != 0, "SIGXFSZ is not pending: {pending:#x}");
        Ok(())
    })();
    let _ = vfs::root_ns().remove(&path);
    r?;
    // Not blocked: its default action ends the program.
    let mut u = T::new("rlimit-fsize-end")?;
    let (fd, path) = file(&mut u, "b")?;
    expect("setrlimit FSIZE 0", set_limit(&mut u, RLIMIT_FSIZE, 0, RLIM_INFINITY), 0)?;
    u.put(0x200, b"x");
    expect("write past the limit", u.call(nr::WRITE, &[fd, u.a(0x200), 1]), -EFBIG)?;
    let _ = vfs::root_ns().remove(&path);
    kassert!(u.p.wait(Some(10 * SEC)).is_some(), "the program did not end");
    kassert!(u.p.status() == Some(proc::status::ExitStatus::Signaled(SIGXFSZ)), "ended with {:?}", u.p.status());
    Ok(())
}

// proves: a setuid over RLIMIT_NPROC marks the thread: its execve is EAGAIN, a fork child keeps the mark
ktest!("ab.rlimit.nproc_exec", Safe, nproc_exec);
fn nproc_exec() -> TestResult {
    let _a = T::new("rlimit-nproc-a")?;
    let _b = T::new("rlimit-nproc-b")?;
    let mut root = T::with("rlimit-nproc-root", 0, false)?;
    root.put(0x300, b"/nonexistent-rlimit-ktest\0");
    let exec = |t: &mut T| t.call(nr::EXECVE, &[t.a(0x300), 0, 0]);
    expect("a plain execve", exec(&mut root), -ENOENT)?;
    expect("setrlimit NPROC 1", set_limit(&mut root, RLIMIT_NPROC, 1, RLIM_INFINITY), 0)?;
    // uid 1000 has two other processes: over the limit of 1, but setuid does not fail.
    expect("setuid(1000)", root.call(nr::SETUID, &[1000]), 0)?;
    expect("execve while over the limit", exec(&mut root), -EAGAIN)?;
    expect("and again", exec(&mut root), -EAGAIN)?;
    expect("setrlimit NPROC 1000", set_limit(&mut root, RLIMIT_NPROC, 1000, RLIM_INFINITY), 0)?;
    expect("execve below it", exec(&mut root), -ENOENT)?;
    // The mark went with that execve: lower again, still no EAGAIN until the next setuid.
    expect("setrlimit NPROC 1", set_limit(&mut root, RLIMIT_NPROC, 1, RLIM_INFINITY), 0)?;
    expect("execve after the mark went", exec(&mut root), -ENOENT)?;
    // A move to root (INIT_USER) is never marked, however many tasks root has.
    let mut r2 = T::with("rlimit-nproc-root2", 0, false)?;
    r2.put(0x300, b"/nonexistent-rlimit-ktest\0");
    expect("setrlimit NPROC 1", set_limit(&mut r2, RLIMIT_NPROC, 1, RLIM_INFINITY), 0)?;
    let keep = u32::MAX as u64;
    expect("setresuid(1000, -1, -1)", r2.call(uapi::ab::nr_more::SETRESUID, &[1000, keep, keep]), 0)?;
    expect("execve as 1000 over the limit", exec(&mut r2), -EAGAIN)?;
    expect("setresuid(0, -1, -1)", r2.call(uapi::ab::nr_more::SETRESUID, &[0, keep, keep]), 0)?;
    expect("execve as root", exec(&mut r2), -ENOENT)?;
    fork_and_mark()
}

/// A fork past its own RLIMIT_NPROC check takes the creator's mark (kernel/fork.c:2194) after the child copied it
/// (`dup_task_struct`, :2143). The child sleeps, so its mark is read where the kernel keeps it.
fn fork_and_mark() -> TestResult {
    let mut f = crate::sx2_ktests::T::with_uid("rlimit-nproc-fork", 0)?;
    f.put(0x300, b"/nonexistent-rlimit-ktest\0");
    let limit = |f: &mut crate::sx2_ktests::T, cur: u64| {
        f.put(0x700, &rlimit(cur, RLIM_INFINITY));
        f.call(nr::PRLIMIT64, &[0, RLIMIT_NPROC as u64, f.a(0x700), 0])
    };
    expect("setrlimit NPROC 1", limit(&mut f, 1), 0)?;
    expect("setuid(1000)", f.call(nr::SETUID, &[1000]), 0)?;
    // Room for the fork itself (its check counts the uid's tasks against the creator's limit).
    expect("setrlimit NPROC 1000000", limit(&mut f, 1_000_000), 0)?;
    let pid = f.clone3_with(0, 17, 0, true);
    kassert!(pid > 0, "fork = {pid}");
    let child = proc::find(pid as u32).ok_or_else(|| alloc::format!("child {pid} not found"))?;
    let marked = child.threads().first().is_some_and(|th| th.prctl().nproc_exceeded());
    kassert!(marked, "the child did not keep the creator's mark");
    expect("setrlimit NPROC 1", limit(&mut f, 1), 0)?;
    expect("the creator's execve after the fork", f.call(nr::EXECVE, &[f.a(0x300), 0, 0]), -ENOENT)?;
    Ok(())
}
