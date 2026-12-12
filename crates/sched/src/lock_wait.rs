//! The scheduler's side of a thread waiting for a kernel `Mutex` (ksync's `SchedHooks`): spinning while the owner
//! runs (INT-W7), and what a holder does while others wait (W67: the long-wait report names it).

use crate::{State, Thread, current_thread, need_resched, pi, table, STARTED};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};

/// `SchedHooks::spin_on_owner` (INT-W7): Linux's `mutex_spin_on_owner` with a deadline. The owner's thread is
/// looked up only when the owner word changes (`u64::MAX`: taken but not yet named, or free: keep trying);
/// its `on_cpu` flag is then one atomic load per round. Never spins for the idle thread, before the scheduler
/// runs, or on a lock this thread itself holds.
pub(crate) fn spin_on_owner(owner: &AtomicU64, deadline_ns: u64, take: &dyn Fn() -> bool) -> bool {
    let me = match current_thread() {
        Some(t) if !t.is_idle() && STARTED.load(Ordering::Acquire) => t.id,
        _ => return false,
    };
    let (mut seen, mut th): (u64, Option<Arc<Thread>>) = (u64::MAX, None);
    let mut round = 0u32;
    loop {
        if take() {
            return true;
        }
        let o = owner.load(Ordering::Acquire);
        if o == me {
            return false;
        }
        if o != seen {
            seen = o;
            th = if o == u64::MAX { None } else { table::get(o) };
            if o != u64::MAX && th.is_none() {
                return false;
            }
        }
        if th.as_ref().is_some_and(|t| !t.ctx.is_on_cpu()) {
            return false;
        }
        round = round.wrapping_add(1);
        if round % 16 == 0 && (need_resched() || time::now_ns() >= deadline_ns) {
            return false;
        }
        core::hint::spin_loop();
    }
}

/// `SchedHooks::holder_state` (W67): the holder's state as the thread table has it; a sleeper the priority-passing
/// book records as waiting for a `Mutex` is `OnLock`. Takes the table's lock and, while anyone waits, the book's.
pub(crate) fn holder_state(id: u64) -> ksync::HolderState {
    use ksync::HolderState as H;
    let Some(t) = table::get(id) else { return H::Gone };
    match t.state() {
        State::Running => H::Running,
        State::Runnable => H::Ready,
        State::Blocking | State::Blocked if pi::waits_on_mutex(id) => H::OnLock,
        State::Blocking | State::Blocked => H::Sleeping,
        State::Dead => H::Gone,
    }
}
