//! PF ktests of the futex wake path as Linux 7.3.1 builds it: a FUTEX_WAKE with nobody waiting skips the bucket
//! lock (the bucket's waiter count, `futex_hb_waiters_pending`), a waker wakes only after its unlock (`WakeQ`), a
//! woken waiter takes no lock to leave (its slot cleared by the waker, `lock_ptr = NULL`) and a plain wait never
//! takes `futex.thread`. Counted with the lock statistics of `futex.bucket` and `futex.thread`; no program runs in
//! a ktest boot, so only the test's own threads use futexes. All `Safe` and rerunnable.

use super::ktests::{KSpace, MS, SEC};
use super::{Deadline, Space};
use crate::Class;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use ktest::{TestResult, kassert, ktest};
use uapi::errno::*;

fn taken(class: &str) -> u64 {
    ksync::stats::class(class).map_or(0, |c| c.acquired)
}

/// Waits until bucket `bi` holds `n` entries (the waiters are asleep or on their way).
fn bucket_holds(t: &super::Table, bi: u32, n: usize) -> TestResult {
    let end = time::now_ns() + 10 * SEC;
    while t.lock(bi).len() < n {
        kassert!(time::now_ns() < end, "only {} of {n} waiters queued in bucket {bi}", t.lock(bi).len());
        crate::sleep_ns(MS / 4);
    }
    Ok(())
}

fn spawn_waiter(name: String, sp: &Arc<KSpace>, word: usize, val: u32) -> Result<crate::JoinHandle, String> {
    let sp = sp.clone();
    crate::spawn(&name, Class::Normal, move || {
        let _ = super::wait(&*sp, KSpace::a(word), false, val, !0, Some(Deadline::Monotonic(time::now_ns() + 30 * SEC)));
    })
    .map_err(|e| format!("spawn: {e:?}"))
}

// Waiters come and go through every way in and out (a plain wait woken, a requeue to another word and a wake
// there, futex_waitv, a timeout, and the PI ways of `pi_ways`); afterwards a FUTEX_WAKE on those words with nobody waiting takes no bucket lock:
// every count went back to zero. A count left too low would lose wake-ups, which the other futex tests catch.
// proves: a FUTEX_WAKE on a word with no waiter takes no bucket lock after waiters came and went every way, PI ways included
ktest!("sc.futex.core.empty_wake_no_lock", Safe, empty_wake_no_lock);
fn empty_wake_no_lock() -> TestResult {
    const N: usize = 8;
    const WAKES: u64 = 2000;
    let sp = KSpace::new(WORDS);
    let t = super::buckets().map_err(|e| format!("table: {e}"))?;
    let bucket_of = |w: usize| sp.key(KSpace::a(w), false, false).map(|k| t.index(&k.key));
    let b0 = bucket_of(0).map_err(|e| format!("key: {e}"))?;
    // A plain wait woken, and waiters requeued from word 0 to word 1 and woken there.
    let mut hs = Vec::new();
    for i in 0..N {
        hs.push(spawn_waiter(format!("sc-fxw-r{i}"), &sp, 0, 0)?);
    }
    bucket_holds(t, b0, N)?;
    kassert!(super::wake(&*sp, KSpace::a(0), false, 1, !0) == Ok(1), "one woken on word 0");
    let moved = super::requeue(&*sp, KSpace::a(0), KSpace::a(1), false, 0, i32::MAX, None);
    kassert!(moved == Ok(N as i64 - 1), "requeue moved {moved:?}");
    kassert!(super::wake(&*sp, KSpace::a(1), false, i32::MAX, !0) == Ok(N as i64 - 1), "the moved ones woken on word 1");
    for h in &hs {
        kassert!(h.join_timeout(10 * SEC), "a waiter did not end");
    }
    // futex_waitv on words 2 and 3, woken on 3; a plain wait on word 4 that times out.
    let sp2 = sp.clone();
    let multi = crate::spawn("sc-fxw-v", Class::Normal, move || {
        let items = [2usize, 3].map(|w| super::WaitvItem { addr: KSpace::a(w), val: 0, flags: super::Flags::from(false) });
        let _ = super::wait_multiple(&*sp2, &items, Some(Deadline::Monotonic(time::now_ns() + 30 * SEC)));
    })
    .map_err(|e| format!("spawn: {e:?}"))?;
    let b3 = bucket_of(3).map_err(|e| format!("key: {e}"))?;
    bucket_holds(t, b3, 1)?;
    kassert!(super::wake(&*sp, KSpace::a(3), false, 1, !0) == Ok(1), "the waitv woken on word 3");
    kassert!(multi.join_timeout(10 * SEC), "the waitv caller did not end");
    kassert!(super::wait(&*sp, KSpace::a(4), false, 0, !0, Some(Deadline::Monotonic(time::now_ns() + 5 * MS))) == Err(ETIMEDOUT), "timeout");
    pi_ways(&sp)?;
    let before = taken("futex.bucket");
    for _ in 0..WAKES {
        for w in 0..WORDS {
            kassert!(super::wake(&*sp, KSpace::a(w), false, 1, !0) == Ok(0), "word {w}: someone woke");
        }
    }
    let n = WORDS as u64 * WAKES;
    let locks = taken("futex.bucket") - before;
    klog::event!(Info, "sc", "futex.empty_wakes", wakes = n, bucket_locks = locks);
    kassert!(locks * 100 < n, "{locks} bucket locks for {n} wakes with nobody waiting");
    Ok(())
}

/// The words `empty_wake_no_lock` uses: 0-4 plain, 5-8 PI (`pi_ways`).
const WORDS: usize = 9;

/// The PI ways in and out of a bucket's count: a FUTEX_LOCK_PI waiter handed the lock by FUTEX_UNLOCK_PI (word 5),
/// one that times out (word 6), and one refused with EDEADLK after its arrival was counted (words 7 and 8: the
/// other thread owns 7 and waits for 8, which this thread owns).
fn pi_ways(sp: &Arc<KSpace>) -> TestResult {
    use super::pi::{lock_pi, unlock_pi};
    let pi_waiter = |name: &str, w: usize, d: Option<u64>| -> Result<(crate::JoinHandle, Arc<AtomicU64>), String> {
        let (s, r) = (sp.clone(), Arc::new(AtomicU64::new(u64::MAX)));
        let r2 = r.clone();
        let h = crate::spawn(name, Class::Normal, move || {
            let got = lock_pi(&*s, KSpace::a(w), false, d.map(|ns| Deadline::Monotonic(time::now_ns() + ns)), false);
            let got = got.and_then(|()| unlock_pi(&*s, KSpace::a(w), false));
            r2.store(got.err().unwrap_or(0) as u64, Ordering::Release);
        })
        .map_err(|e| format!("spawn: {e:?}"))?;
        Ok((h, r))
    };
    let queued = |w: usize| -> TestResult {
        let end = time::now_ns() + 10 * SEC;
        while sp.w(w).load(Ordering::SeqCst) & super::FUTEX_WAITERS == 0 {
            kassert!(time::now_ns() < end, "word {w}: no PI waiter queued");
            crate::sleep_ns(MS / 4);
        }
        Ok(())
    };
    let ended = |h: &(crate::JoinHandle, Arc<AtomicU64>)| -> Result<i64, String> {
        kassert!(h.0.join_timeout(10 * SEC), "a PI waiter did not end");
        Ok(h.1.load(Ordering::Acquire) as i64)
    };
    kassert!(lock_pi(&**sp, KSpace::a(5), false, None, true).is_ok(), "trylock of word 5");
    let handed = pi_waiter("sc-fxw-pi5", 5, None)?;
    queued(5)?;
    kassert!(unlock_pi(&**sp, KSpace::a(5), false).is_ok(), "unlock of word 5");
    kassert!(ended(&handed)? == 0, "the waiter on word 5 did not get and give back the lock");
    kassert!(lock_pi(&**sp, KSpace::a(6), false, None, true).is_ok(), "trylock of word 6");
    let late = pi_waiter("sc-fxw-pi6", 6, Some(20 * MS))?;
    let r = ended(&late)?;
    kassert!(r == ETIMEDOUT, "the waiter on word 6 answered {r}, not ETIMEDOUT");
    kassert!(unlock_pi(&**sp, KSpace::a(6), false).is_ok(), "unlock of word 6");
    kassert!(lock_pi(&**sp, KSpace::a(8), false, None, true).is_ok(), "trylock of word 8");
    let s = sp.clone();
    let cross = crate::spawn("sc-fxw-pi7", Class::Normal, move || {
        if lock_pi(&*s, KSpace::a(7), false, None, true).is_ok() {
            let _ = lock_pi(&*s, KSpace::a(8), false, None, false);
            let _ = unlock_pi(&*s, KSpace::a(8), false);
            let _ = unlock_pi(&*s, KSpace::a(7), false);
        }
    })
    .map_err(|e| format!("spawn: {e:?}"))?;
    queued(8)?;
    let r = lock_pi(&**sp, KSpace::a(7), false, None, false);
    kassert!(r == Err(EDEADLK), "the cycle over words 7 and 8: {r:?}");
    kassert!(unlock_pi(&**sp, KSpace::a(8), false).is_ok(), "unlock of word 8");
    kassert!(cross.join_timeout(10 * SEC), "the other owner did not end");
    kassert!((5..WORDS).all(|w| sp.w(w).load(Ordering::SeqCst) == 0), "a PI word is still owned");
    Ok(())
}

// One waiter and one waker take turns 500 times on one word. A plain wait takes the bucket once to queue, the
// wake once; the woken waiter leaves without a lock, and nothing takes `futex.thread` (slot 0 is an atomic).
// (Its woken waiter's look at the bucket says little about the wake after the unlock: with one waiter the waker
// unlocks right after the wake. `wake_after_unlock` shows that.)
// proves: a FUTEX_WAKE of one waiter takes the bucket lock once and no thread lock
ktest!("sc.futex.core.wake_takes_bucket_once", Safe, wake_takes_bucket_once);
fn wake_takes_bucket_once() -> TestResult {
    const ROUNDS: u32 = 500;
    let sp = KSpace::new(2);
    let t = super::buckets().map_err(|e| format!("table: {e}"))?;
    let bi = sp.key(KSpace::a(0), false, false).map(|k| t.index(&k.key)).map_err(|e| format!("key: {e}"))?;
    let held = Arc::new(AtomicU64::new(0));
    let (sp2, held2) = (sp.clone(), held.clone());
    let (b_before, t_before) = (taken("futex.bucket"), taken("futex.thread"));
    let waiter = crate::spawn("sc-fxw-once", Class::Normal, move || {
        for r in 0..ROUNDS {
            while sp2.w(0).load(Ordering::SeqCst) == r {
                match super::wait(&*sp2, KSpace::a(0), false, r, !0, Some(Deadline::Monotonic(time::now_ns() + 30 * SEC))) {
                    Ok(()) => {
                        // The waker is done with the bucket before this thread runs again.
                        if t.bucket(bi).try_lock().is_none() {
                            held2.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    Err(EAGAIN) => {}
                    Err(_) => return,
                }
            }
        }
    })
    .map_err(|e| format!("spawn: {e:?}"))?;
    let end = time::now_ns() + 60 * SEC;
    let wid = waiter.id();
    // Asleep in its wait: looked at in the thread table, not in the bucket (that would count as a lock).
    let asleep = || crate::table::get(wid).is_some_and(|th| th.state() == crate::State::Blocked);
    for r in 0..ROUNDS {
        while !asleep() {
            kassert!(time::now_ns() < end, "round {r}: the waiter never slept");
            crate::yield_now();
        }
        sp.w(0).store(r + 1, Ordering::SeqCst);
        kassert!(super::wake(&*sp, KSpace::a(0), false, 1, !0) == Ok(1), "round {r}: nobody woken");
    }
    kassert!(waiter.join_timeout(10 * SEC), "the waiter did not end");
    // Per round: the wait's setup, the wake, and the waiter's own look above (a try_lock counts as a take); a
    // woken waiter that locked the bucket again to leave (before PF) made it four.
    let bucket = taken("futex.bucket") - b_before;
    let thread = taken("futex.thread") - t_before;
    let found_held = held.load(Ordering::SeqCst);
    klog::event!(Info, "sc", "futex.wake_locks", rounds = ROUNDS, bucket_locks = bucket, thread_locks = thread, woken_found_held = found_held);
    kassert!(thread == 0, "{thread} futex.thread locks for {ROUNDS} plain waits");
    kassert!(bucket <= 3 * ROUNDS as u64 + ROUNDS as u64 / 10, "{bucket} futex.bucket locks for {ROUNDS} rounds (3 each)");
    kassert!(found_held == 0, "{found_held} of {ROUNDS} woken waiters found the bucket still held");
    Ok(())
}

// `wake_up_q` after the unlock: 128 waiters on one word, woken by one FUTEX_WAKE(INT_MAX); the first of them to
// run again tries the bucket's lock at once (the others leave without touching it, so nothing but the waker can
// hold it). Woken under the lock, that first one runs on the other vCPU while the waker still holds the bucket to
// wake the other 127; woken from the WakeQ, nobody holds it then (no other thread uses the word). With the wake put
// back under the lock it showed in 21 to 35 of the 64 rounds of each of five boots (with 16 waiters the window was
// too short: 3 of 5 boots missed it); the boot has two vCPUs or more (one could not show it).
// proves: FUTEX_WAKE wakes its waiters only after the bucket lock is released
ktest!("sc.futex.core.wake_after_unlock", Safe, wake_after_unlock);
fn wake_after_unlock() -> TestResult {
    const N: usize = 128;
    const ROUNDS: u32 = 64;
    kassert!(crate::online_cpus() >= 2, "one vCPU: a woken waiter cannot run while its waker holds the bucket");
    let sp = KSpace::new(1);
    let t = super::buckets().map_err(|e| format!("table: {e}"))?;
    let bi = sp.key(KSpace::a(0), false, false).map(|k| t.index(&k.key)).map_err(|e| format!("key: {e}"))?;
    let held = Arc::new(AtomicU64::new(0));
    for r in 0..ROUNDS {
        sp.w(0).store(r, Ordering::SeqCst);
        let first = Arc::new(AtomicU64::new(0));
        let mut hs = Vec::new();
        for i in 0..N {
            let (sp2, held2, first2) = (sp.clone(), held.clone(), first.clone());
            let h = crate::spawn(&format!("sc-fxw-u{i}"), Class::Normal, move || {
                let woken = super::wait(&*sp2, KSpace::a(0), false, r, !0, Some(Deadline::Monotonic(time::now_ns() + 30 * SEC))) == Ok(());
                if woken && first2.fetch_add(1, Ordering::SeqCst) == 0 && t.bucket(bi).try_lock().is_none() {
                    held2.fetch_add(1, Ordering::SeqCst);
                }
            })
            .map_err(|e| format!("spawn: {e:?}"))?;
            hs.push(h);
        }
        bucket_holds(t, bi, N)?;
        sp.w(0).store(r + 1, Ordering::SeqCst);
        kassert!(super::wake(&*sp, KSpace::a(0), false, i32::MAX, !0) == Ok(N as i64), "round {r}: not all {N} woken");
        for h in &hs {
            kassert!(h.join_timeout(10 * SEC), "round {r}: a waiter did not end");
        }
    }
    let found = held.load(Ordering::SeqCst);
    klog::event!(Info, "sc", "futex.wake_after_unlock", rounds = ROUNDS, first_found_held = found);
    kassert!(found == 0, "in {found} of {ROUNDS} rounds the first woken waiter ran while the bucket was still held");
    Ok(())
}
