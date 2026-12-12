//! RV-8: RLIMIT_NPROC at set*uid and execve as Linux 7.3.1 (PF_NPROC_EXCEEDED): a setuid, setreuid or setresuid
//! that moves the process to a real uid already over its RLIMIT_NPROC does not fail (too many programs do not check
//! it, kernel/sys.c:536 `flag_nproc_exceeded`), it marks the thread, and that thread's next execve answers EAGAIN
//! while the uid is still over the limit (fs/exec.c:1905); below it again, the mark goes. A fork that passes its own
//! RLIMIT_NPROC check clears the creator's mark (kernel/fork.c:2194) after the child copied it (`TaskPrctl::inherit`). Root (the initial
//! user namespace's uid 0, INIT_USER) is never marked. V2 keeps credentials per thread group, so the group's
//! threads have all moved when this runs; Linux counts the new uid before the caller's own task moves, which is
//! the count without this group's threads.

use crate::task::{threads_of_uid, Thread};
use crate::Process;
use uapi::ab::rlimit::RLIMIT_NPROC;
use uapi::errno::*;
use vfs::Errno;

fn limit(p: &Process) -> u64 {
    p.limits.get(RLIMIT_NPROC).map_or(u64::MAX, |l| l.cur)
}

/// `flag_nproc_exceeded` after a credential change of `p` by thread `t` from real uid `old` to `new`.
pub(crate) fn uid_changed(p: &Process, t: &Thread, old: u32, new: u32) {
    if old == new {
        return;
    }
    let others = threads_of_uid(new).saturating_sub(p.threads().len() as u64);
    let over = new != 0 && others > limit(p);
    t.prctl().set_nproc_exceeded(over);
    if over {
        klog::event!(Info, "proc", "nproc.exceeded", pid = p.pid, uid = new, limit = limit(p));
    }
}

impl Process {
    /// execve's first check (`do_execveat_common`): EAGAIN while the thread is marked and its real uid still has
    /// more tasks than RLIMIT_NPROC; otherwise the mark goes.
    pub fn exec_nproc_check(&self, t: &Thread) -> Result<(), Errno> {
        if t.prctl().nproc_exceeded() && threads_of_uid(self.real_uid()) > limit(self) {
            klog::event!(Info, "proc", "exec.nproc", pid = self.pid, uid = self.real_uid());
            return Err(EAGAIN);
        }
        t.prctl().set_nproc_exceeded(false);
        Ok(())
    }
}
