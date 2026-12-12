//! One thread's numbers for listings (`ps`, /proc/<pid>/stat, the MCP tools): its class, state, CPU time and
//! switches, read lock-free from the thread.

use crate::attr::Policy;
use crate::{Class, State, Thread, table};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

/// One thread for listings.
#[derive(Clone, Debug)]
pub struct ThreadStat {
    pub id: u64,
    pub name: String,
    pub class: Class,
    /// SC-7a: thread group (tgid; 0 = kernel thread).
    pub group: u64,
    pub state: &'static str,
    pub cpu: usize,
    pub pinned: Option<usize>,
    pub rt_prio: u8,
    /// CPU time, the running slice included (= user_ns + system_ns).
    pub runtime_ns: u64,
    pub migrations: u64,
    pub wakeups: u64,
    /// SC-6: user/system split, voluntary/involuntary switches, nice, policy, affinity narrowed or not.
    pub user_ns: u64,
    pub system_ns: u64,
    pub nvcsw: u64,
    pub nivcsw: u64,
    pub nice: i32,
    pub policy: Policy,
    pub affinity_all: bool,
    /// SC-7a: longest wake-to-run wait while Interactive (ns).
    pub wait_max_ns: u64,
}

/// Every thread's numbers; empty when the heap cannot hold the list (a few hundred threads make it a block above
/// 32 KiB, and the callers can be in contexts where only a contiguous run serves it).
pub fn thread_stats() -> Vec<ThreadStat> {
    let all = table::snapshot();
    let mut v = Vec::new();
    if v.try_reserve_exact(all.len()).is_err() {
        return v;
    }
    v.extend(all.iter().map(|t| stat_of(t)));
    v
}

/// One thread's numbers. /proc/<pid>/stat reads one: a list of every thread per read cost O(threads) memory each
/// time, and under `top` it was the panic of 6.11.2026 (85880 bytes not available).
pub fn thread_stat(id: u64) -> Option<ThreadStat> {
    table::get(id).map(|t| stat_of(&t))
}

fn stat_of(t: &Thread) -> ThreadStat {
    let ct = t.cpu_times();
    ThreadStat {
        id: t.id,
        name: t.name.clone(),
        class: t.class(),
        group: t.group(),
        state: match t.state() {
            State::Runnable => "runnable",
            State::Running | State::Blocking => "running",
            State::Blocked => "sleeping",
            State::Dead => "dead",
        },
        cpu: t.last_cpu(),
        pinned: t.pinned(),
        rt_prio: if t.policy().is_rt() { t.user_rt.load(Ordering::Relaxed) } else { t.rt_prio() },
        runtime_ns: ct.total_ns(),
        migrations: t.migrations(),
        wakeups: t.wakeups.load(Ordering::Relaxed),
        user_ns: ct.user_ns,
        system_ns: ct.system_ns,
        nvcsw: ct.nvcsw,
        nivcsw: ct.nivcsw,
        nice: t.nice(),
        policy: t.policy(),
        affinity_all: t.affine_all.load(Ordering::Acquire),
        wait_max_ns: t.interactive_wait_max(),
    }
}
