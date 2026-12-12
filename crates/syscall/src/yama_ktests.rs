//! RV-2 ktests (rerunnable; the scopes QEMU only): Yama's ptrace scope as Linux 7.3.1 (security/yama/yama_lsm.c) for the
//! attach-mode calls, with held processes of uid 1000 (rule 11; `ab6_ktests::T`): descendants only, the tracer a
//! process named with PR_SET_PTRACER and its descendants, anyone, the relation cleared or ended with its tracer's
//! group, CAP_SYS_PTRACE, and the scopes 0, 2 and 3. `/proc/<pid>/mem`, fork and execve are the ABI case
//! abi-yama's (a played call has no current process).

use crate::ab6_ktests::T;
use ktest::{TestResult, kassert, ktest};
use crate::sx2_ktests::expect;
use proc::yama::{PTRACE_SCOPE, YAMA_SCOPE_NO_ATTACH, YAMA_SCOPE_RELATIONAL};
use uapi::ab::nr_more::{PIDFD_GETFD, PIDFD_OPEN, PROCESS_VM_READV};
use uapi::errno::*;
use uapi::nr;

const SEC: u64 = 1_000_000_000;
const PR_SET_PTRACER: u64 = 0x5961_6d61;
const NO_PID: u64 = 0x3fff_fff0;

/// process_vm_readv of 8 bytes of `target`'s scratch memory by `t`.
fn readv(t: &mut T, target: &T) -> i64 {
    let mut b = alloc::vec::Vec::new();
    for (base, len) in [(t.a(0x3000), 8u64), (target.a(0x100), 8)] {
        b.extend_from_slice(&base.to_le_bytes());
        b.extend_from_slice(&len.to_le_bytes());
    }
    t.put(0x200, &b);
    t.call(PROCESS_VM_READV, &[target.p.pid as u64, t.a(0x200), 1, t.a(0x210), 1, 0])
}

fn getfd(t: &mut T, target: &T) -> i64 {
    let pfd = t.call(PIDFD_OPEN, &[target.p.pid as u64, 0]);
    if pfd < 0 {
        return pfd;
    }
    let r = t.call(PIDFD_GETFD, &[pfd as u64, 0, 0]);
    let _ = t.call(nr::CLOSE, &[pfd as u64]);
    if r >= 0 {
        let _ = t.call(nr::CLOSE, &[r as u64]);
    }
    r
}

fn ptracer(t: &mut T, who: u64) -> i64 {
    t.call(nr::PRCTL, &[PR_SET_PTRACER, who, 0, 0, 0])
}

fn may(t: &mut T, target: &T) -> bool {
    readv(t, target) == 8
}

// proves: Yama scope 1 lets a uid-1000 process attach only to its descendants or to a process that named it with PR_SET_PTRACER
ktest!("ab.yama.relations", Safe, relations);
fn relations() -> TestResult {
    let mut a = T::new("yama-a")?;
    let mut b = T::new("yama-b")?;
    let mut d = T::new("yama-d")?;
    let mut c = T::child_of("yama-c", &a.p)?;
    let g = T::child_of("yama-g", &c.p)?;
    kassert!(PTRACE_SCOPE.load(core::sync::atomic::Ordering::Relaxed) == YAMA_SCOPE_RELATIONAL, "the boot's scope is not 1");
    expect("a sibling (ppid 0 both)", readv(&mut a, &b), -EPERM)?;
    expect("a sibling, pidfd_getfd", getfd(&mut a, &b), -EPERM)?;
    expect("its child", readv(&mut a, &c), 8)?;
    kassert!(getfd(&mut a, &c) >= 0, "pidfd_getfd of its child");
    expect("its grandchild", readv(&mut a, &g), 8)?;
    expect("its parent", readv(&mut c, &a), -EPERM)?;
    // b names a: a and a's descendants may, nobody else.
    expect("PR_SET_PTRACER(a)", ptracer(&mut b, a.p.pid as u64), 0)?;
    expect("the named tracer", readv(&mut a, &b), 8)?;
    kassert!(getfd(&mut a, &b) >= 0, "pidfd_getfd by the named tracer");
    expect("a descendant of the named tracer", readv(&mut c, &b), 8)?;
    expect("not the named tracer", readv(&mut d, &b), -EPERM)?;
    // A new call replaces the relation; 0 deletes it.
    expect("PR_SET_PTRACER(d)", ptracer(&mut b, d.p.pid as u64), 0)?;
    kassert!(may(&mut d, &b) && !may(&mut a, &b), "the relation was not replaced");
    expect("PR_SET_PTRACER(0)", ptracer(&mut b, 0), 0)?;
    expect("cleared", readv(&mut d, &b), -EPERM)?;
    expect("PR_SET_PTRACER(no such pid)", ptracer(&mut b, NO_PID), -EINVAL)?;
    expect("still cleared after EINVAL", readv(&mut d, &b), -EPERM)?;
    // PR_SET_PTRACER_ANY, also as the int -1.
    for any in [u64::MAX, 0xffff_ffff] {
        expect("PR_SET_PTRACER(ANY)", ptracer(&mut b, any), 0)?;
        expect("anyone", readv(&mut d, &b), 8)?;
        expect("PR_SET_PTRACER(0)", ptracer(&mut b, 0), 0)?;
    }
    Ok(())
}

ktest!("ab.yama.tracer_ends", Safe, tracer_ends);
/// The relation names the tracer's group: once that group ended its former child (now reparented) may not.
fn tracer_ends() -> TestResult {
    let tracee = T::new("yama-tracee")?;
    let mut tracee = tracee;
    let e = T::new("yama-tracer")?;
    let mut f = T::child_of("yama-tracer-child", &e.p)?;
    expect("PR_SET_PTRACER(e)", ptracer(&mut tracee, e.p.pid as u64), 0)?;
    expect("a descendant of the tracer", readv(&mut f, &tracee), 8)?;
    e.p.kill(9);
    kassert!(e.p.wait(Some(10 * SEC)).is_some(), "the tracer did not end");
    drop(e);
    expect("the tracer's group ended", readv(&mut f, &tracee), -EPERM)?;
    Ok(())
}

/// Restores scope 1 however the test ends (scope 3 is set behind the sysctl's back, which would lock it).
struct Scope;
impl Drop for Scope {
    fn drop(&mut self) {
        PTRACE_SCOPE.store(YAMA_SCOPE_RELATIONAL, core::sync::atomic::Ordering::Relaxed);
    }
}

// The scope is the whole machine's: never changed on a running desktop (QEMU only).
// proves: Yama scopes 0 to 3 refuse attaching as Linux: 0 by ids only, 2 the capability only, 3 nobody
ktest!("ab.yama.scopes", QemuAll, scopes);
fn scopes() -> TestResult {
    let _restore = Scope;
    let ys = "/proc/sys/kernel/yama/ptrace_scope";
    let mut a = T::new("yama-scope-a")?;
    let b = T::new("yama-scope-b")?;
    let c = T::child_of("yama-scope-c", &a.p)?;
    let mut root = T::with("yama-scope-root", 0, false)?;
    // Scope 1: CAP_SYS_PTRACE passes without a relation.
    expect("root, scope 1", readv(&mut root, &b), 8)?;
    kassert!(vfs::root_ns().write_file(ys, b"0", Some(0)) == Ok(1), "write 0");
    expect("a sibling, scope 0", readv(&mut a, &b), 8)?;
    kassert!(vfs::root_ns().write_file(ys, b"2", Some(0)) == Ok(1), "write 2");
    expect("its child, scope 2", readv(&mut a, &c), -EPERM)?;
    expect("root, scope 2", readv(&mut root, &b), 8)?;
    PTRACE_SCOPE.store(YAMA_SCOPE_NO_ATTACH, core::sync::atomic::Ordering::Relaxed);
    expect("root, scope 3", readv(&mut root, &b), -EPERM)?;
    expect("its child, scope 3", readv(&mut a, &c), -EPERM)?;
    PTRACE_SCOPE.store(YAMA_SCOPE_RELATIONAL, core::sync::atomic::Ordering::Relaxed);
    expect("its child, scope 1 again", readv(&mut a, &c), 8)?;
    // The same thread group never asks Yama, in any scope.
    PTRACE_SCOPE.store(YAMA_SCOPE_NO_ATTACH, core::sync::atomic::Ordering::Relaxed);
    kassert!(a.p.may_attach(&a.p, false), "its own group under scope 3");
    Ok(())
}
