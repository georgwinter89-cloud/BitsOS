//! WaitQueue, Mutex and Completion with a real blocking "scheduler": std threads park on a condvar through
//! `SchedHooks` exactly as kernel threads do through sched (prepare_to_block / block / wake, spurious returns
//! allowed). Checks no lost wake-ups under stress, timeouts, wake_one not being swallowed by a waiter that
//! times out, and that waiting with a spin lock held is reported.

use ksync::{Completion, HolderState, LongWait, Mutex, SchedHooks, SpinLock, ThreadRef, WaitQueue, lockdep, stats};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, OnceLock};
use std::time::{Duration, Instant};

struct Slot {
    woken: std::sync::Mutex<bool>,
    cv: Condvar,
}

struct StdSched {
    start: Instant,
    slots: std::sync::Mutex<HashMap<u64, Arc<Slot>>>,
    blocks: AtomicU64,
    /// SC-7b: the scheduler's view of priority passing, as `sched::pi` keeps it: per mutex address the recorded
    /// waiters and the owner they lend to (a waiter's read of the owner word, or the acquirer's report).
    pi: std::sync::Mutex<HashMap<usize, (usize, Option<u64>)>>,
    pi_waits: AtomicU64,
    pi_ends: AtomicU64,
    /// Threads inside `block` now, by `ksync::thread_id` (W67: `holder_state`).
    asleep: std::sync::Mutex<HashSet<u64>>,
}

static NEXT: AtomicU64 = AtomicU64::new(1);
thread_local! {
    static ME: u64 = NEXT.fetch_add(1, Ordering::Relaxed);
}

impl StdSched {
    fn slot(&self, id: u64) -> Arc<Slot> {
        self.slots
            .lock()
            .unwrap()
            .entry(id)
            .or_insert_with(|| Arc::new(Slot { woken: std::sync::Mutex::new(false), cv: Condvar::new() }))
            .clone()
    }
}

impl SchedHooks for StdSched {
    fn current(&self) -> ThreadRef {
        ThreadRef(ME.with(|m| *m))
    }
    fn prepare_to_block(&self) {
        let s = self.slot(self.current().0);
        *s.woken.lock().unwrap() = false;
    }
    fn block(&self, deadline_ns: Option<u64>) {
        self.blocks.fetch_add(1, Ordering::Relaxed);
        let me = self.current().0;
        // Keyed as the owner word names threads.
        let tid = ksync::thread_id();
        self.asleep.lock().unwrap().insert(tid);
        let _awake = Awake(self, tid);
        let s = self.slot(me);
        let mut w = s.woken.lock().unwrap();
        while !*w {
            match deadline_ns {
                Some(d) => {
                    let now = self.now_ns();
                    if now >= d {
                        return;
                    }
                    w = s.cv.wait_timeout(w, Duration::from_nanos(d - now)).unwrap().0;
                }
                None => w = s.cv.wait(w).unwrap(),
            }
        }
    }
    fn wake(&self, t: ThreadRef) {
        let s = self.slot(t.0);
        *s.woken.lock().unwrap() = true;
        s.cv.notify_all();
    }
    fn yield_now(&self) {
        std::thread::yield_now();
    }
    fn now_ns(&self) -> u64 {
        self.start.elapsed().as_nanos() as u64
    }
    fn pi_wait(&self, lock: usize, owner: &AtomicU64) -> bool {
        let mut m = self.pi.lock().unwrap();
        let e = m.entry(lock).or_insert((0, None));
        let o = owner.load(Ordering::SeqCst);
        if e.0 == 0 || e.1.is_none() {
            e.1 = (o != u64::MAX).then_some(o);
        }
        e.0 += 1;
        self.pi_waits.fetch_add(1, Ordering::Relaxed);
        true
    }
    fn pi_acquired(&self, lock: usize, waited: bool) {
        let mut m = self.pi.lock().unwrap();
        let e = m.entry(lock).or_insert((0, None));
        if waited {
            e.0 -= 1;
            self.pi_ends.fetch_add(1, Ordering::Relaxed);
        }
        e.1 = Some(ksync::thread_id());
    }
    fn pi_gave_up(&self, lock: usize) {
        let mut m = self.pi.lock().unwrap();
        if let Some(e) = m.get_mut(&lock) {
            e.0 -= 1;
        }
        self.pi_ends.fetch_add(1, Ordering::Relaxed);
    }
    fn holder_state(&self, id: u64) -> HolderState {
        if self.asleep.lock().unwrap().contains(&id) { HolderState::Sleeping } else { HolderState::Running }
    }
    fn pi_released(&self, lock: usize) {
        let mut m = self.pi.lock().unwrap();
        if let Some(e) = m.get_mut(&lock)
            && e.1 == Some(ksync::thread_id())
        {
            e.1 = None;
        }
    }
}

/// Takes a thread out of `asleep` however `block` returns.
struct Awake<'a>(&'a StdSched, u64);
impl Drop for Awake<'_> {
    fn drop(&mut self) {
        self.0.asleep.lock().unwrap().remove(&self.1);
    }
}

impl StdSched {
    /// Whether the scheduler would lend this lock's waiters to the calling holder (or no waiter is recorded).
    fn lends_to_me(&self, lock: usize) -> bool {
        let m = self.pi.lock().unwrap();
        m.get(&lock).is_none_or(|e| e.0 == 0 || e.1 == Some(ksync::thread_id()))
    }
}

fn install() -> &'static StdSched {
    static S: OnceLock<&'static StdSched> = OnceLock::new();
    S.get_or_init(|| {
        let s: &'static StdSched =
            Box::leak(Box::new(StdSched {
                start: Instant::now(),
                slots: Default::default(),
                blocks: AtomicU64::new(0),
                pi: Default::default(),
                pi_waits: AtomicU64::new(0),
                pi_ends: AtomicU64::new(0),
                asleep: Default::default(),
            }));
        ksync::set_sched_hooks(s);
        ksync::set_long_wait_hook(record_long_wait);
        s
    })
}

#[test]
fn ping_pong_never_loses_a_wake() {
    install();
    let wq = Arc::new(WaitQueue::new());
    let turn = Arc::new(AtomicU64::new(0));
    const ROUNDS: u64 = 20_000;
    let (wq2, t2) = (wq.clone(), turn.clone());
    let other = std::thread::spawn(move || {
        for i in 0..ROUNDS {
            assert!(wq2.wait_until_timeout(|| t2.load(Ordering::Acquire) == 2 * i + 1, 10_000_000_000), "lost wake at {i}");
            t2.store(2 * i + 2, Ordering::Release);
            wq2.wake_all();
        }
    });
    for i in 0..ROUNDS {
        turn.store(2 * i + 1, Ordering::Release);
        wq.wake_all();
        assert!(wq.wait_until_timeout(|| turn.load(Ordering::Acquire) == 2 * i + 2, 10_000_000_000), "lost wake at {i}");
    }
    other.join().unwrap();
}

/// SC-7b: whatever the interleaving, every holder that has recorded waiters is the owner they lend to (the owner
/// word and the waiter count are SeqCst on both sides), and every recorded wait ends (acquired or given up).
#[test]
fn priority_passing_always_knows_the_holder() {
    let s = install();
    let m = Arc::new(Mutex::named("t.hooks.pi", 0u64));
    let addr = &*m as *const Mutex<u64> as usize;
    let wrong = Arc::new(AtomicU64::new(0));
    let hs: Vec<_> = (0..8)
        .map(|i| {
            let (m, wrong) = (m.clone(), wrong.clone());
            std::thread::spawn(move || {
                for k in 0..2_000 {
                    let g = if (i + k) % 5 == 0 {
                        match m.lock_timeout(20_000) {
                            Some(g) => g,
                            None => continue,
                        }
                    } else {
                        m.lock()
                    };
                    for _ in 0..30 {
                        std::hint::spin_loop();
                    }
                    if !install().lends_to_me(addr) {
                        wrong.fetch_add(1, Ordering::Relaxed);
                    }
                    drop(g);
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(wrong.load(Ordering::Relaxed), 0, "a holder was not the recorded owner while waiters lent to it");
    let e = *s.pi.lock().unwrap().get(&addr).unwrap_or(&(0, None));
    assert_eq!(e.0, 0, "recorded waiters left");
    assert!(s.pi_waits.load(Ordering::Relaxed) > 0, "nobody slept, the test proved nothing");
}

#[test]
fn sleeping_mutex_under_contention() {
    let s = install();
    let before = s.blocks.load(Ordering::Relaxed);
    let m = Arc::new(Mutex::named("t.hooks.mutex", 0u64));
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let m = m.clone();
            std::thread::spawn(move || {
                for _ in 0..3_000 {
                    let mut g = m.lock();
                    *g += 1;
                    // Hold it a little so others really sleep.
                    for _ in 0..50 {
                        std::hint::spin_loop();
                    }
                    drop(g);
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(*m.lock(), 24_000);
    assert_eq!(m.waiters(), 0);
    let st = stats::class("t.hooks.mutex").unwrap();
    assert_eq!(st.acquired, 24_001);
    assert!(st.contended > 0);
    // Some of the contention ended in a real sleep (not only in the spin phase).
    assert!(s.blocks.load(Ordering::Relaxed) > before);
}

#[test]
fn mutex_lock_timeout() {
    install();
    let m = Arc::new(Mutex::named("t.hooks.timeout", ()));
    let g = m.lock();
    let m2 = m.clone();
    let t = std::thread::spawn(move || {
        let t0 = Instant::now();
        let r = m2.lock_timeout(30_000_000).is_none();
        (r, t0.elapsed())
    });
    let (timed_out, took) = t.join().unwrap();
    assert!(timed_out);
    assert!(took >= Duration::from_millis(30), "{took:?}");
    drop(g);
    assert_eq!(stats::class("t.hooks.timeout").unwrap().timeouts, 1);
    assert!(m.lock_timeout(1_000_000_000).is_some());
}

#[test]
fn abandoned_counts_over_cpu_slots() {
    // PF-2: failed try_locks and timeouts from several "CPUs" (host threads) land in their own slots and are
    // summed exactly when read.
    install();
    ksync::prepare_cpus(64);
    let m = Arc::new(Mutex::named("t.hooks.abandon_slots", ()));
    let g = m.lock();
    let hs: Vec<_> = (0..4)
        .map(|_| {
            let m = m.clone();
            std::thread::spawn(move || {
                for _ in 0..25 {
                    assert!(m.try_lock().is_none());
                }
                assert!(m.lock_timeout(2_000_000).is_none());
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    drop(g);
    let st = stats::class("t.hooks.abandon_slots").unwrap();
    assert_eq!(st.try_failed, 100, "{st:?}");
    assert_eq!(st.timeouts, 4, "{st:?}");
    assert_eq!(st.acquired, 1, "{st:?}");
    assert!(stats::spread("t.hooks.abandon_slots").unwrap().covered >= 4);
}

#[test]
fn completion_wakes_all_and_times_out() {
    install();
    let c = Arc::new(Completion::new());
    assert!(!c.wait_timeout(20_000_000));
    let done = Arc::new(AtomicUsize::new(0));
    let hs: Vec<_> = (0..6)
        .map(|_| {
            let (c, d) = (c.clone(), done.clone());
            std::thread::spawn(move || {
                c.wait();
                d.fetch_add(1, Ordering::SeqCst);
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(20));
    c.complete();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(done.load(Ordering::SeqCst), 6);
}

/// A counting semaphore on WaitQueue + wake_one with waiters that give up after short deadlines and retry,
/// next to long-deadline waiters: every token is taken, none is stranded with sleepers around.
#[test]
fn semaphore_with_timeouts_strands_no_token() {
    install();
    let wq = Arc::new(WaitQueue::new());
    let tokens = Arc::new(AtomicU64::new(0));
    let taken = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    const N: u64 = 20_000;
    let take = |t: &AtomicU64| {
        let mut v = t.load(Ordering::Acquire);
        while v > 0 {
            match t.compare_exchange(v, v - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(x) => v = x,
            }
        }
        false
    };
    let hs: Vec<_> = (0..6)
        .map(|i| {
            let (wq, tokens, taken, stop) = (wq.clone(), tokens.clone(), taken.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    // Odd threads use very short deadlines.
                    let to = if i % 2 == 1 { 50_000 } else { 5_000_000_000 };
                    if wq.wait_until_timeout(|| take(&tokens) || stop.load(Ordering::Acquire), to) && !stop.load(Ordering::Acquire) {
                        taken.fetch_add(1, Ordering::AcqRel);
                    }
                }
            })
        })
        .collect();
    let t0 = Instant::now();
    for _ in 0..N {
        tokens.fetch_add(1, Ordering::AcqRel);
        wq.wake_one();
    }
    while taken.load(Ordering::Acquire) < N {
        assert!(t0.elapsed() < Duration::from_secs(20), "tokens left: {}", tokens.load(Ordering::Acquire));
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.store(true, Ordering::Release);
    wq.wake_all();
    for h in hs {
        h.join().unwrap();
    }
    assert_eq!(taken.load(Ordering::Acquire), N);
}

#[test]
fn waiting_with_a_spin_lock_held_is_reported() {
    install();
    if !lockdep::enabled() {
        return;
    }
    let l = SpinLock::named("t.hooks.spin_wait", ());
    let wq = WaitQueue::new();
    let (_, n) = lockdep::expect_violations(|| {
        let _g = l.lock();
        assert!(!wq.wait_until_timeout(|| false, 1_000_000));
    });
    assert!(n >= 1);
    assert!(lockdep::list().iter().any(|v| v.kind == ksync::ViolationKind::SleepUnderSpin && v.held == "t.hooks.spin_wait"));
}

// ---- W67: a long waiter names the holder ----

/// The long-wait reports so far with the reporting waiter's thread (every test's; each filters by its own lock name).
static LONG: std::sync::Mutex<Vec<(u64, LongWait)>> = std::sync::Mutex::new(Vec::new());

fn record_long_wait(w: &LongWait) {
    LONG.lock().unwrap().push((ksync::thread_id(), *w));
}

fn reports(name: &str) -> Vec<LongWait> {
    LONG.lock().unwrap().iter().filter(|w| w.1.name == name).map(|w| w.1).collect()
}

fn reports_by(name: &str, waiter: u64) -> Vec<LongWait> {
    LONG.lock().unwrap().iter().filter(|w| w.1.name == name && w.0 == waiter).map(|w| w.1).collect()
}

/// W67: a thread that sleeps longer than a slice for a mutex names who holds it, what that thread does (asleep
/// here), where it took the lock (this file, the holder's `lock` line) and how long it has held it at least. Fails
/// without the slice reports (no report), without the site (`#[track_caller]`) or with the waiter's own line.
#[test]
fn a_long_waiter_names_the_holder_and_its_site() {
    install();
    let m = Arc::new(Mutex::named("t.hooks.hold", ()));
    let taken = Arc::new(Completion::new());
    let (m2, t2) = (m.clone(), taken.clone());
    let line = line!() + 2;
    let holder = std::thread::spawn(move || {
        let _g = m2.lock();
        let id = ksync::thread_id();
        t2.complete();
        // Asleep through the scheduler (`block`), as a holder waiting for its disk is; its end half a slice off the
        // waiter's slice beat, so no report meets the holder awake on its way to the release.
        Completion::new().wait_timeout(3 * ksync::HOLD_SLICE_NS + ksync::HOLD_SLICE_NS / 2);
        id
    });
    taken.wait();
    let t0 = Instant::now();
    drop(m.lock());
    let waited = t0.elapsed().as_nanos() as u64;
    let id = holder.join().unwrap();
    let r = reports("t.hooks.hold");
    assert!(r.len() >= 2, "a wait of {waited} ns gave {} reports, want one per slice of {} ns", r.len(), ksync::HOLD_SLICE_NS);
    for w in &r {
        let h = w.holder.expect("the owner word names the holder");
        assert_eq!(h.id, id, "the report names another thread than the holder");
        assert_eq!(h.state, HolderState::Sleeping, "the holder sleeps in block");
        let site = w.site.expect("the site of the holder's lock");
        assert!(site.file().ends_with("hooks.rs") && site.line() == line, "site {site} is not the holder's lock at line {line}");
    }
    let last = r.last().unwrap();
    assert!(last.held_ns >= ksync::HOLD_SLICE_NS, "held {} ns at least by its last report", last.held_ns);
    assert!(r.windows(2).all(|p| p[1].held_ns > p[0].held_ns), "the hold grows from report to report");
}

/// W67: the slices keep a waiter in its place: of two threads sleeping for one mutex across several slices, the
/// one that came first takes it first. Fails when a slice takes the waiter off the queue and queues it again at the
/// back (the second waiter overtakes at its own slice).
#[test]
fn slices_keep_the_waiters_order() {
    install();
    let m = Arc::new(Mutex::named("t.hooks.order", ()));
    let g = m.lock();
    let order = Arc::new(std::sync::Mutex::new(Vec::new()));
    let start = |who: u32| {
        let (m, order) = (m.clone(), order.clone());
        std::thread::spawn(move || {
            let _g = m.lock();
            order.lock().unwrap().push(who);
        })
    };
    let first = start(1);
    // The first waiter sleeps (a wait queue's waiter count), then the second comes, a slice minus a bit later, so
    // their slice timers fall apart.
    while m.waiters() == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_nanos(ksync::HOLD_SLICE_NS / 2));
    let second = start(2);
    while m.waiters() < 2 {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_nanos(3 * ksync::HOLD_SLICE_NS));
    assert!(reports("t.hooks.order").len() >= 4, "both waiters reported across their slices");
    drop(g);
    first.join().unwrap();
    second.join().unwrap();
    assert_eq!(*order.lock().unwrap(), vec![1, 2], "the waiter that came first took the lock first");
}

/// W67: a bounded wait reports per slice too and still ends at its own deadline: the slices make it neither
/// shorter nor longer (B4).
#[test]
fn a_timed_lock_reports_and_ends_at_its_deadline() {
    install();
    let m = Arc::new(Mutex::named("t.hooks.timed_hold", ()));
    let g = m.lock();
    let m2 = m.clone();
    let t0 = Instant::now();
    let r = std::thread::spawn(move || m2.lock_timeout(2 * ksync::HOLD_SLICE_NS + ksync::HOLD_SLICE_NS / 2).is_none()).join().unwrap();
    let took = t0.elapsed().as_nanos() as u64;
    drop(g);
    assert!(r, "the timed lock gave up");
    assert!(took >= 2 * ksync::HOLD_SLICE_NS + ksync::HOLD_SLICE_NS / 2, "it gave up after {took} ns, before its deadline");
    assert_eq!(reports("t.hooks.timed_hold").len(), 2, "one report per whole slice of the bounded wait");
}

/// W67: a lock handed on while a thread still waits for it: that waiter's reports name the new holder, and its hold
/// counts from the hand-over, not from the first holder's. H1 holds for one and a half slices with W1 and W2 queued;
/// W1 takes it next and holds for two slices; W2's first report on W1 shows less held time than its last one on H1.
/// Fails without the reset at a change of holder (W1 would be charged with H1's time).
#[test]
fn a_waiter_counts_the_hold_from_the_hand_over() {
    install();
    let m = Arc::new(Mutex::named("t.hooks.handover", ()));
    let taken = Arc::new(Completion::new());
    let (m1, t1) = (m.clone(), taken.clone());
    let h1 = std::thread::spawn(move || {
        let _g = m1.lock();
        t1.complete();
        Completion::new().wait_timeout(ksync::HOLD_SLICE_NS + ksync::HOLD_SLICE_NS / 2);
        ksync::thread_id()
    });
    taken.wait();
    let waiter = |hold_ns: u64| {
        let m = m.clone();
        std::thread::spawn(move || {
            let _g = m.lock();
            Completion::new().wait_timeout(hold_ns);
            ksync::thread_id()
        })
    };
    let w1 = waiter(2 * ksync::HOLD_SLICE_NS);
    while m.waiters() < 1 {
        std::thread::sleep(Duration::from_millis(1));
    }
    let w2 = waiter(0);
    let (h1, w1, w2) = (h1.join().unwrap(), w1.join().unwrap(), w2.join().unwrap());
    let r = reports_by("t.hooks.handover", w2);
    let on = |id: u64| r.iter().filter(|w| w.holder.is_some_and(|h| h.id == id)).collect::<Vec<_>>();
    let (first, second) = (on(h1), on(w1));
    assert!(!first.is_empty() && !second.is_empty(), "W2 reported on both holders: {r:?}");
    let (last_h1, first_w1) = (first.last().unwrap().held_ns, second[0].held_ns);
    assert!(first_w1 < last_h1, "W2's first report on the new holder says {first_w1} ns held, its last on the first one {last_h1} ns");
}
