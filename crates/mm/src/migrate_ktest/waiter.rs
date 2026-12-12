//! A thread of the program that maps and unmaps while compaction works through its memory is never kept waiting:
//! `mm.migrate.waiter_first` (the migrator walking the test's own heap) and `mm.migrate.waiter_all` (the
//! machine-wide compaction, `compact_all` through /proc/sys/vm/compact_memory's path) share one race.

use super::*;

/// Calls the mapper of a waiter test makes and the pause between two of them.
const CALLS: u64 = 200;
const PAUSE_NS: u64 = 50_000;
/// Migrations that may end during one call: the one in flight when the caller went to sleep for the space's lock,
/// one more whose count came late; twice that for what a preemption of the caller can add. Without the standing
/// back a call saw hundreds (626 and 1613 in the runs of 11.11.2026).
const AHEAD_MAX: u64 = 4;
/// How long the program's other thread keeps interrupts off at a time: a CPU that answers a shootdown slowly, so
/// a migration holds the space longer than a waiter spins and the waiter sleeps.
const DEAF_NS: u64 = 150_000;

/// What the mapper of a waiter test saw.
#[derive(Clone, Default)]
struct Mapped {
    calls: u64,
    ahead_max: u64,
    ahead_sum: u64,
    worst_ns: u64,
    err: Option<String>,
}

/// `last_idle` once the compactor of a waiter test has ended: no pass of it can come any more.
const NO_PASS: u64 = u64::MAX;
/// Frames the compactor of `waiter_first` hands to the migrator between two yields (`compact_all` yields per slice).
const PASS_SLICE: u64 = 32;

/// The compactor of a waiter test as the mapper and the event see it: its passes, those that moved nothing, the
/// number of the last of them.
#[derive(Default)]
struct Compactor {
    passes: AtomicU64,
    idle: AtomicU64,
    last_idle: AtomicU64,
}

/// One round of the mapper: a page of its own mapping unmapped, mapped again, written, protected and opened,
/// with a pause after each call; for every call the migrations that ended while it ran. After `CALLS` calls it
/// goes on while `unmet()` (the scanner never stood back yet) and compaction still moves pages: it ends once a
/// pass of the compactor that started after the `CALLS` calls moved nothing (`c.last_idle`), once the compactor
/// is gone (`NO_PASS`), or at `stop` (the test gave up waiting for it). Under a loaded host the first calls may all
/// fall between two of the scanner's visits to the space; a pass that moves nothing takes no space's lock, so after
/// it no meeting can come. A pass that was already running at the last call does not count: it may have gone past
/// the space before.
fn mapper(a: &AddressSpace, m: u64, pages: u64, out: &mut Mapped, unmet: &dyn Fn() -> bool, c: &Compactor, stop: &AtomicBool) -> Result<(), String> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    // Set when the `CALLS` calls are done: the first pass number that started after them (the next one may be
    // running already).
    let mut after = None;
    while !stop.load(SeqCst) {
        if out.calls >= CALLS {
            let first = *after.get_or_insert_with(|| c.passes.load(SeqCst) + 2);
            if !unmet() || c.last_idle.load(SeqCst) >= first {
                break;
            }
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let (pg, va) = (x % pages, m + (x % pages) * P);
        for step in 0..5 {
            let (t, n0) = (time::now_ns(), migrate::ANON_MOVED.get());
            match step {
                0 => a.sys_munmap(va, P).map_err(e)?,
                1 => a.sys_mmap(va, P, RW, AP | MAP_FIXED, 0).map(|_| ()).map_err(e)?,
                2 => a.write_u64(va, word(pg, 0)).map_err(e)?,
                3 => a.sys_mprotect(va, P, PROT_READ).map(|_| ()).map_err(e)?,
                _ => a.sys_mprotect(va, P, RW).map(|_| ()).map_err(e)?,
            }
            let n = migrate::ANON_MOVED.get() - n0;
            out.calls += 1;
            out.ahead_max = out.ahead_max.max(n);
            out.ahead_sum += n;
            out.worst_ns = out.worst_ns.max(time::now_ns() - t);
            sched::sleep_ns(PAUSE_NS);
        }
    }
    Ok(())
}

/// The program's other thread: the space loaded on its CPU, reading the heap with interrupts off for `DEAF_NS` at
/// a time; a read that meets a page a migration holds faults and waits for the space's lock like any fault.
fn deaf_reader(a: &AddressSpace, m: u64, pages: u64, r: &Race) {
    let mut i = 0u64;
    while !r.stop.load(SeqCst) {
        let mut frozen = None;
        {
            let _irq = hal::cpu::IrqGuard::new();
            paging::activate(a.root());
            let t = time::now_ns();
            while frozen.is_none() && time::now_ns() - t < DEAF_NS {
                i = (i + 2) % pages;
                match probe::user_read(m + i * P) {
                    Ok(Ok(v)) if v == 0xC0_0000 + i => {}
                    Ok(Err(_)) => frozen = Some(m + i * P),
                    _ => {
                        r.bad.fetch_add(1, SeqCst);
                    }
                }
            }
        }
        if let Some(va) = frozen {
            r.faults.fetch_add(1, SeqCst);
            if a.handle_user_fault(va, PF_U).is_err() {
                r.bad.fetch_add(1, SeqCst);
            }
        }
        r.passes.fetch_add(1, SeqCst);
    }
}

/// Which compactor works through the heap while the program's threads race it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// The migrator `compact_all` uses (`migrate::migrate_frame`), frame by frame over the test's own heap.
    Heap,
    /// The machine-wide compaction itself (`compact::compact_memory`: `compact_all(Manual)`), pass after pass.
    Machine,
}

/// One pass of `walk` over the heap of `pages` pages at `m` (whether a frame moved, stood back or found no target
/// is in the counters the test reads).
fn pass(walk: Walk, a: &AddressSpace, m: u64, pages: u64, r: &Race) {
    match walk {
        Walk::Machine => {
            crate::compact::compact_memory();
        }
        Walk::Heap => {
            for i in (0..pages).step_by(2) {
                if r.stop.load(SeqCst) {
                    break;
                }
                match phys_of(a, m + i * P) {
                    Ok(phys) => {
                        migrate::migrate_frame(phys, Kind::User);
                    }
                    Err(_) => {
                        r.bad.fetch_add(1, SeqCst);
                    }
                }
                if i % (2 * PASS_SLICE) == 0 {
                    sched::yield_now();
                }
            }
        }
    }
}

/// The frames of the heap's kept pages (every other one).
fn heap_frames(a: &AddressSpace, m: u64, pages: u64) -> Result<Vec<u64>, String> {
    (0..pages).step_by(2).map(|i| phys_of(a, m + i * P)).collect()
}

/// The race of both waiter tests: while `walk` moves a fragmented 64 MiB heap, pass after pass, a thread of the
/// program on the compactor's CPU keeps unmapping, mapping, writing and protecting pages of the same space, and
/// another on the other CPU reads the heap and answers shootdowns slowly. The scanner did stand back (it takes
/// the space's lock for every frame and stands back once a thread sleeps for it), it did move pages of the heap,
/// and nothing reads wrong; on real hardware no call of the mapper has more than `AHEAD_MAX` migrations end while
/// it runs (judged on real hardware only, Georg 27.11.2026: the host's stolen vCPU time inflates the count).
fn race(walk: Walk, name: &str) -> TestResult {
    let aps = crate::tlb_ktest::aps();
    let Some(&cpu) = aps.first() else { return ktest::fail("one CPU: the compactor needs another (run with -smp 2 or more)") };
    if walk == Walk::Machine {
        // The allocator hands out the lowest free block: built right after a compaction, the heap lies in the
        // pageblocks it cleared at the bottom, where the migrate scanner starts. Built after the suite's other
        // tests without it, the heap may lie above where the scanners meet, and no pass touches it (the red of
        // mm/20-heap-smp16 on 26.11.2026: 178 heap pages moved, 50 of 51 passes nothing).
        crate::compact::compact_memory();
    }
    let a = Arc::new(lazy()?);
    a.set_thp_disabled(true);
    let pages = 64 * 256;
    let m = a.sys_mmap(BASE, pages * P, RW, AP | MAP_FIXED, 0).map_err(e)?;
    for i in 0..pages {
        a.write_u64(m + i * P, 0xC0_0000 + i).map_err(e)?;
    }
    for i in (1..pages).step_by(2) {
        a.sys_munmap(m + i * P, P).map_err(e)?;
    }
    let frames0 = heap_frames(&a, m, pages)?;
    let own = 64;
    let m2 = a.sys_mmap(BASE + (1 << 32), own * P, RW, AP | MAP_FIXED, 0).map_err(e)?;
    for pg in 0..own {
        a.write_u64(m2 + pg * P, word(pg, 0)).map_err(e)?;
    }
    let _s = probe::user_probes().map_err(e)?;
    let (moved0, yielded0) = (migrate::ANON_MOVED.get(), crate::aspace::migrate::YIELDED.get());
    let race = Race::new();
    let c = Arc::new(Compactor::default());
    let there = sched::SpawnOpts { cpu: Some(cpu), pin: true, ..sched::SpawnOpts::default() };
    let here = sched::SpawnOpts { cpu: Some(sched::current_cpu()), ..there };
    let (a2, r2, c2) = (a.clone(), race.clone(), c.clone());
    let compactor = sched::spawn_with("mm-migrate-compactor", sched::Class::Background, there, move || {
        while !r2.stop.load(SeqCst) {
            let n0 = migrate::ANON_MOVED.get();
            pass(walk, &a2, m, pages, &r2);
            let p = c2.passes.fetch_add(1, SeqCst) + 1;
            if migrate::ANON_MOVED.get() == n0 {
                c2.idle.fetch_add(1, SeqCst);
                c2.last_idle.store(p, SeqCst);
            }
        }
        // No pass comes any more: the mapper's extra calls must not wait for one.
        c2.last_idle.store(NO_PASS, SeqCst);
    })
    .map_err(e)?;
    let (a3, r3) = (a.clone(), race.clone());
    let reader = sched::spawn_with("mm-migrate-deaf", sched::Class::Normal, here, move || deaf_reader(&a3, m, pages, &r3)).map_err(e);
    let seen = Arc::new(ksync::SpinLock::new(Mapped::default()));
    let (a4, s4, c4, r4) = (a.clone(), seen.clone(), c.clone(), race.clone());
    let mapping = reader.and_then(|reader| {
        let h = sched::spawn_with("mm-migrate-mapper", sched::Class::Normal, there, move || {
            let mut out = Mapped::default();
            let unmet = || crate::aspace::migrate::YIELDED.get() == yielded0;
            out.err = mapper(&a4, m2, own, &mut out, &unmet, &c4, &r4.stop).err();
            *s4.lock() = out;
        });
        h.map(|h| (reader, h)).map_err(e)
    });
    let ended = match &mapping {
        Ok((_, h)) => h.join_timeout(120 * SEC),
        Err(_) => false,
    };
    race.stop.store(true, SeqCst);
    let mut all = compactor.join_timeout(30 * SEC);
    if let Ok((reader, _)) = &mapping {
        all &= reader.join_timeout(30 * SEC);
    }
    mapping?;
    let (passes, idle) = (c.passes.load(SeqCst), c.idle.load(SeqCst));
    kassert!(ended, "the mapper did not end ({passes} compactor passes, {idle} of them moved nothing)");
    kassert!(all, "the compactor or the reader did not end");
    let s = seen.lock().clone();
    let (moved, yielded) = (migrate::ANON_MOVED.get() - moved0, crate::aspace::migrate::YIELDED.get() - yielded0);
    let heap_moved = heap_frames(&a, m, pages)?.iter().zip(&frames0).filter(|(x, y)| x != y).count();
    klog::event!(Info, "mm", "ktest.migrate_waiter", test = name, calls = s.calls, ahead_max = s.ahead_max, ahead_sum = s.ahead_sum, worst_us = s.worst_ns / 1000,
        moved = moved, heap_moved = heap_moved, yielded = yielded, passes = passes, idle_passes = idle, reader_faults = race.faults.load(SeqCst), reader_rounds = race.passes.load(SeqCst));
    if let Some(x) = s.err {
        return Err(x);
    }
    if !hal::cpu::detect().hypervisor {
        kassert!(s.ahead_max <= AHEAD_MAX, "{} migrations ended while one call of the mapper ran ({} over {} calls, the worst took {} us): the scanner went ahead of a waiting thread",
            s.ahead_max, s.ahead_sum, s.calls, s.worst_ns / 1000);
    }
    kassert!(moved > 0, "compaction moved no page of the heap while the mapper ran: nothing was tested");
    kassert!(heap_moved > 0, "compaction moved {moved} pages, none of them the heap's ({passes} passes): nothing was tested");
    kassert!(yielded > 0, "the scanner never met a thread waiting for the space: nothing was tested ({moved} moved, {heap_moved} of the heap)");
    let bad = race.bad.load(SeqCst);
    kassert!(bad == 0, "{bad} wrong reads of the heap");
    for i in (0..pages).step_by(2) {
        let v = a.read_u64(m + i * P).map_err(e)?;
        kassert!(v == 0xC0_0000 + i, "heap page {i} reads {v:#x}");
    }
    Ok(())
}

/// A program is never kept waiting by compaction's migrator (`race`): the compactor walks the test's own heap
/// through `migrate::migrate_frame`, the migrator `compact_all` uses, so the heap is its work whatever the suite
/// left before it. The standing back is the migrator's (`aspace::migrate::waited_for`); it answers `Moved::Stays`
/// as a taken lock does.
///
/// Judges time: `AHEAD_MAX` counts the migrations during a call's wall time, which the host's stolen vCPU time
/// inflates; so it is judged on real hardware only (Georg 27.11.2026), and QEMU judges what is correct.
///
/// Class Screen: on the Mini-PC it runs without the desktop (host/tests/minipc/ktests.py `BARE_FILTER`), where its
/// 150 us with interrupts off disturb no picture and `AHEAD_MAX` is judged.
fn waiter_first() -> TestResult {
    race(Walk::Heap, "waiter_first")
}
ktest!("mm.migrate.waiter_first", Screen, waiter_first);

/// The machine-wide compaction stands back for a waiting program (Georg 28.11.2026: the cover waiter_first lost in
/// wave 61): `compact_all(Manual)`, the run of /proc/sys/vm/compact_memory, works through the race's heap pass
/// after pass with its own scanners while the program's threads map and fault on the same space. QemuOnly as
/// `mm.migrate.compact`: it compacts the whole machine; what it judges is correctness.
fn waiter_all() -> TestResult {
    race(Walk::Machine, "waiter_all")
}
ktest!("mm.migrate.waiter_all", QemuOnly, waiter_all);
