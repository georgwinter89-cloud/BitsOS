//! RV-8: RLIMIT_CPU as Linux 7.3.1 (kernel/time/posix-cpu-timers.c:1049 `check_process_timers`): the limit is in
//! seconds of the process's CPU time (user + system of all its threads). At the soft limit the process gets
//! SIGXCPU and the soft limit moves up a second (`rlim_cur = soft + 1`), so SIGXCPU comes once per CPU second; at
//! the hard limit SIGKILL. The timer service (`itimer`) looks while the soft limit is set: armed by setrlimit /
//! prlimit64 (kernel/sys.c:1545) and by fork (kernel/fork.c:1745).

use crate::group::Group;
use uapi::ab::rlimit::{RLIM_INFINITY, RLIMIT_CPU};
use uapi::ab::signal::{SIGKILL, SIGXCPU};

const NS: u64 = 1_000_000_000;

/// Whether group `g` has a soft CPU limit (the service then watches it).
pub(crate) fn set(g: &Group) -> bool {
    g.limits.get(RLIMIT_CPU).is_some_and(|l| l.cur != RLIM_INFINITY)
}

/// The check at CPU time `prof_ns`: signals what is due and answers the CPU time left until the next check (None:
/// no limit, or the process was killed).
pub(crate) fn check(g: &Group, prof_ns: u64) -> Option<u64> {
    let l = g.limits.get(RLIMIT_CPU)?;
    if l.cur == RLIM_INFINITY {
        return None;
    }
    if l.max != RLIM_INFINITY && prof_ns >= l.max.saturating_mul(NS) {
        klog::event!(Info, "proc", "rlimit.cpu_hard", pid = g.tgid, seconds = l.max);
        g.send_signal(SIGKILL);
        return None;
    }
    let mut soft_ns = l.cur.saturating_mul(NS);
    if prof_ns >= soft_ns {
        klog::event!(Info, "proc", "rlimit.cpu_soft", pid = g.tgid, seconds = l.cur);
        g.send_signal(SIGXCPU);
        g.limits.set_cur(RLIMIT_CPU, l.cur + 1);
        soft_ns = soft_ns.saturating_add(NS);
    }
    Some(soft_ns.saturating_sub(prof_ns))
}
