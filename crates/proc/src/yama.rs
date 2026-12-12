//! RV-2: Yama's ptrace scope (linux-7.3.1/security/yama/yama_lsm.c), the one LSM V2 has. An attach-mode access to
//! another process (`/proc/<pid>/mem`, process_vm_readv/writev, pidfd_getfd) passes Linux's ptrace checks
//! (`Process::may_ptrace`) and then this: scope 1 (the default, as on CachyOS) only one's own descendants, a process
//! the target named with PR_SET_PTRACER (or a descendant of it, or anyone it allowed), or a holder of
//! CAP_SYS_PTRACE in the target's user namespace; scope 2 only that capability; scope 3 nobody.
//!
//! The relation is kept per thread group as Linux keys it (`current->group_leader`): one per tracee, replaced by
//! every PR_SET_PTRACER, kept across execve, not given to a fork. Linux drops it when the tracer's task is freed;
//! here it names the tracer's group weakly, so it ends with that group (a thread of it ending does not end it).

use crate::cred::{ns_capable, Cap};
use crate::group::Group;
use crate::Process;
use alloc::sync::{Arc, Weak};
use core::sync::atomic::{AtomicU64, Ordering};

/// `kernel.yama.ptrace_scope`: 1 (YAMA_SCOPE_RELATIONAL) at boot; the sysctl writes it.
pub static PTRACE_SCOPE: AtomicU64 = AtomicU64::new(YAMA_SCOPE_RELATIONAL);
pub const YAMA_SCOPE_DISABLED: u64 = 0;
pub const YAMA_SCOPE_RELATIONAL: u64 = 1;
pub const YAMA_SCOPE_CAPABILITY: u64 = 2;
pub const YAMA_SCOPE_NO_ATTACH: u64 = 3;

/// Who may attach to a group besides its ancestors (`struct ptrace_relation`).
#[derive(Clone)]
pub enum Tracer {
    /// PR_SET_PTRACER_ANY.
    Anyone,
    /// This group and its descendants.
    Group(Weak<Group>),
}

impl Group {
    /// PR_SET_PTRACER from a thread of this group: `Some` replaces the relation, `None` (arg 0) deletes it.
    pub fn set_ptracer(&self, t: Option<Tracer>) {
        *self.ptracer.lock() = t;
    }
}

/// `task_is_descendant`: `child` is `ancestor` or below it, by the parent links (reparenting to a subreaper or
/// init keeps them as Linux's `real_parent`). Each step looks its parent up on its own (`crate::find`), so the
/// process table's lock is held for one lookup at a time, never for a whole walk a program can make deep. A walk
/// longer than there can be pids is a loop: not a descendant.
pub fn is_descendant(ancestor: &Arc<Group>, child: &Arc<Group>) -> bool {
    let mut g = child.clone();
    for _ in 0..=crate::pid_max() {
        if Arc::ptr_eq(&g, ancestor) {
            return true;
        }
        let pp = g.ppid();
        if pp == 0 {
            return false;
        }
        // The parent is looked up by its pid, without the table lock across the walk: when `g` still names it
        // after the lookup, it was the live parent (exit reparents the children under the table lock before the
        // parent can be reaped and its pid given again), not a newer process with a reused pid.
        match crate::find(pp) {
            Some(p) if g.ppid() == pp => g = p.group().clone(),
            _ => return false,
        }
    }
    false
}

/// `ptracer_exception_found` (V2 traces nothing, so no active tracer counts): the relation `target` set names
/// anyone, or a group `me` is or descends from.
fn exception_found(me: &Arc<Group>, target: &Group) -> bool {
    let t = target.ptracer.lock().clone();
    match t {
        Some(Tracer::Anyone) => true,
        Some(Tracer::Group(w)) => w.upgrade().is_some_and(|tracer| is_descendant(&tracer, me)),
        None => false,
    }
}

/// `yama_ptrace_access_check` for an attach of `me` to `target` (another thread group).
pub fn may_attach(me: &Process, target: &Process) -> bool {
    let cap = || ns_capable(&me.cred(), &target.cred().user_ns, Cap::SysPtrace);
    let ok = match PTRACE_SCOPE.load(Ordering::Relaxed) {
        YAMA_SCOPE_DISABLED => true,
        YAMA_SCOPE_RELATIONAL => is_descendant(me.group(), target.group()) || exception_found(me.group(), target.group()) || cap(),
        YAMA_SCOPE_CAPABILITY => cap(),
        YAMA_SCOPE_NO_ATTACH => false,
        // The sysctl lets no other value in.
        _ => false,
    };
    if !ok {
        klog::event!(Info, "proc", "yama.attach_refused", pid = me.pid, target = target.pid, scope = PTRACE_SCOPE.load(Ordering::Relaxed));
    }
    ok
}
