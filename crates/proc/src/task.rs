//! Threads (Linux tasks): one kernel thread per user thread runs `UserContext::execute` in a loop and hands
//! syscalls to the `syscall` crate; user page faults go to the address space first (lazy fill), a fault it
//! cannot serve ends the group with the V2 message (R3).
//!
//! `TASKS` keeps every user thread by tid from its creation (`find_thread`, the id allocator; a clone's caller can
//! tkill the new thread at once). tids come from the same id space as pids (`crate::next_id`). The running thread
//! finds itself without it, as Linux's `current`: its scheduler thread names it (`current_thread`, `current`).

use crate::group::Group;
use crate::signal::AltStack;
use crate::{Process, SpawnError};
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use hal::entry::{ReturnReason, UserContext};
use hal::xsave::RegDump;
use ksync::{Completion, OnceRef, SpinLock};

/// Keys of the threads' parts of their groups' signal state (unique for the kernel's life; 0 = none).
static SIG_KEYS: AtomicU64 = AtomicU64::new(1);

/// What a restarted `restart_syscall` continues (Linux `restart_block`: sleeps and timed futex waits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// nanosleep / relative clock_nanosleep: the monotonic deadline and where the time left goes.
    Sleep { deadline: u64, rmtp: u64 },
    /// A timed FUTEX_WAIT / FUTEX_WAIT_BITSET (`futex_wait_restart`, kernel/futex/waitwake.c): the same wait
    /// to the same absolute deadline (on CLOCK_REALTIME when `realtime`).
    Futex { uaddr: u64, shared: bool, val: u32, bitset: u32, deadline: u64, realtime: bool },
}

pub struct Thread {
    tid: AtomicU32,
    /// The scheduler's id of the kernel thread that runs it (0 before it started); shared with its signal
    /// part (kicks).
    kthread: Arc<AtomicU64>,
    /// AB-6: the key of its part of the group's signal state, and its TIF_SIGPENDING flag (shared with it).
    sig_key: u64,
    sigflag: Arc<AtomicBool>,
    /// The blocked mask it starts with (its creator's; 0 for programs the kernel starts).
    start_mask: AtomicU64,
    /// trapno, error code and cr2 of the last fault signal (Linux `thread.trap_nr/error_code/cr2`; kept
    /// stale like Linux, every frame shows them).
    trap: SpinLock<[u64; 3]>,
    /// The restart block of an interrupted sleep (`restart_block`).
    restart: SpinLock<Option<Restart>>,
    /// The V2 fault message (R3) of a fault signal not yet taken, with its signal: logged and kept as the
    /// end message when the fault's default action ends the group.
    fault_msg: SpinLock<Option<crate::deliver::FaultNote>>,
    /// Set once when the thread starts (lock-free: the syscall path reads it on every call).
    kt: ksync::Once<Arc<sched::Thread>>,
    group: Arc<Group>,
    /// `set_tid_address` / CLONE_CHILD_CLEARTID: cleared and futex-woken when the thread ends.
    pub clear_child_tid: AtomicU64,
    /// `set_robust_list`: the head SC-5's futex code walks when the thread ends.
    pub robust_list: AtomicU64,
    /// Told to end alone: its own exit(2), or a sibling's execve.
    exit_req: AtomicBool,
    /// Its exit(2) code (low 8 bits).
    code: AtomicU32,
    /// Set by execve: the run loop takes the group's new image.
    pub(crate) new_image: AtomicBool,
    /// `sigaltstack`: per thread as on Linux (`current->sas_ss_*`).
    alt: SpinLock<AltStack>,
    done: Completion,
    /// AB-5: what prctl keeps per task (Linux `task_struct` fields; `crate::prctl_state`).
    pub(crate) pr: crate::prctl_state::TaskPrctl,
    /// Completed by the creator once it copied its scheduling attributes to this thread (fork/clone); the
    /// thread waits for it before its first user instruction.
    attrs_ready: Completion,
    /// FS-16: its own cwd/root/umask (Linux `task->fs`) once it left its image's: unshare(CLONE_FS), or a
    /// CLONE_THREAD without CLONE_FS. None = the image's (`Process::image_fs`), shared by the group's threads.
    own_fs: SpinLock<Option<Arc<vfs::FsState>>>,
    /// SX-IPC: its SEM_UNDO list and the namespaces it made segments in.
    ipc: crate::ipc::ThreadIpc,
    /// FSR: its place on the count of its image's fd table (`vfs::fpos::FdUse`): a table one thread uses lets
    /// read, write and lseek skip a regular file's position lock (Linux `fdget_pos`). Taken before the thread
    /// runs, moved by execve to a new table, given back when it ends.
    fd_use: SpinLock<Option<vfs::fpos::FdUse>>,
    /// L7-PROC: the pidfs inode number of this thread's pid (0 until a thread pidfd asks; `pidfd::ino_of`).
    pub(crate) pidfs_ino: AtomicU64,
}

/// PF-7: a syscall's view of the calling thread's cwd/root/umask (`vfs::sys::Sys::fs`): taken from the thread (and
/// its `proc.fs`, the line all the program's threads share) at the first use and held to the end of the call; a call
/// that never asks, as read on an fd, pays nothing.
pub struct ThreadFs<'a> {
    thread: &'a Thread,
    image: &'a Process,
    held: core::cell::OnceCell<Arc<vfs::FsState>>,
}

impl<'a> ThreadFs<'a> {
    pub fn new(thread: &'a Thread, image: &'a Process) -> Self {
        ThreadFs { thread, image, held: core::cell::OnceCell::new() }
    }
}

impl vfs::sys::FsSource for ThreadFs<'_> {
    fn state(&self) -> &vfs::FsState {
        self.held.get_or_init(|| self.thread.fs(self.image))
    }
}

impl Thread {
    pub(crate) fn new(tid: u32, group: &Arc<Group>) -> Arc<Thread> {
        Arc::new(Thread {
            tid: AtomicU32::new(tid),
            kthread: Arc::new(AtomicU64::new(0)),
            sig_key: SIG_KEYS.fetch_add(1, Ordering::Relaxed),
            sigflag: Arc::new(AtomicBool::new(false)),
            start_mask: AtomicU64::new(0),
            trap: SpinLock::named("proc.trap", [0; 3]),
            restart: SpinLock::named("proc.restart", None),
            fault_msg: SpinLock::named("proc.faultmsg", None),
            kt: ksync::Once::new(),
            group: group.clone(),
            clear_child_tid: AtomicU64::new(0),
            robust_list: AtomicU64::new(0),
            exit_req: AtomicBool::new(false),
            code: AtomicU32::new(0),
            new_image: AtomicBool::new(false),
            alt: SpinLock::named("proc.altstack", AltStack::DISABLED),
            done: Completion::new(),
            pr: crate::prctl_state::TaskPrctl::new(),
            attrs_ready: Completion::new(),
            own_fs: SpinLock::named("proc.ownfs", None),
            ipc: crate::ipc::ThreadIpc::new(),
            fd_use: SpinLock::named("proc.fduse", None),
            pidfs_ino: AtomicU64::new(0),
        })
    }
    /// FSR: from now on this thread counts on `fds` (and no longer on the table it counted on before).
    pub(crate) fn count_on(&self, fds: &vfs::fd::FdTable) {
        let old = self.fd_use.lock().replace(vfs::fpos::FdUse::new(fds));
        drop(old);
    }
    /// FSR: the thread ended (or never ran): its table has one user less.
    pub(crate) fn uncount(&self) {
        let old = self.fd_use.lock().take();
        drop(old);
    }
    /// SX-IPC: what this thread holds of SysV IPC.
    pub fn ipc(&self) -> &crate::ipc::ThreadIpc {
        &self.ipc
    }
    /// FS-16: the file-system state this thread's calls use (Linux `current->fs`): its own, else its image's.
    /// `p` is the thread's image.
    pub fn fs(&self, p: &Process) -> Arc<vfs::FsState> {
        self.own_fs().unwrap_or_else(|| p.image_fs())
    }
    pub(crate) fn own_fs(&self) -> Option<Arc<vfs::FsState>> {
        self.own_fs.lock().clone()
    }
    /// Puts `fs` in place as the thread's own state (None: back to the image's); the old one is dropped
    /// outside the lock (a `Path` may take locks when it goes).
    pub(crate) fn set_own_fs(&self, fs: Option<Arc<vfs::FsState>>) {
        let old = core::mem::replace(&mut *self.own_fs.lock(), fs);
        drop(old);
    }
    /// AB-5: the prctl state of this task (comm, pdeath signal, no_new_privs, timer slack, ...).
    pub fn prctl(&self) -> &crate::prctl_state::TaskPrctl {
        &self.pr
    }
    pub fn tid(&self) -> u32 {
        self.tid.load(Ordering::Acquire)
    }
    /// SX-2: the thread's id as its own pid namespace numbers it (`task_pid_vnr(current)`: gettid, the
    /// CLONE_CHILD_SETTID word, robust-list owner ids).
    pub fn vtid(&self) -> u32 {
        let tid = self.tid();
        self.group.pid_ns.nr(tid).unwrap_or(tid)
    }
    /// AB-6: the key of this thread's signal part (`signal::To::Thread`).
    pub fn sig_key(&self) -> u64 {
        self.sig_key
    }
    pub(crate) fn sig_flag(&self) -> Arc<AtomicBool> {
        self.sigflag.clone()
    }
    pub(crate) fn kthread_cell(&self) -> Arc<AtomicU64> {
        self.kthread.clone()
    }
    pub(crate) fn start_mask(&self) -> u64 {
        self.start_mask.load(Ordering::Acquire)
    }
    /// The mask the thread starts with (set by its creator before it starts).
    pub(crate) fn set_start_mask(&self, m: u64) {
        self.start_mask.store(m, Ordering::Release);
    }
    /// Linux `signal_pending()` for this thread: a signal it does not block, a stop to take part in, or the
    /// group's end. Lock-free (the flag `Signals::recalc` keeps).
    pub fn signal_pending(&self) -> bool {
        self.sigflag.load(Ordering::Acquire) || self.group.group_exited()
    }
    /// Its blocked mask.
    pub fn blocked(&self) -> u64 {
        self.group.signals.raw(|s| s.blocked_of(self.sig_key))
    }
    /// A signal to this thread from the kernel on behalf of itself (`send_sig(sig, current, 0)`: SI_USER
    /// with its own pid and uid; FS-3's SIGPIPE).
    pub fn send_signal(&self, sig: u32) -> crate::signal::Sent {
        let (pid, uid) = self.group.ids_seen_by(&self.group);
        let info = crate::signal::SigInfo::user(sig, uapi::ab::siginfo::SI_USER, pid, uid);
        self.group.send_info(info, crate::signal::To::Thread(self.sig_key), false).unwrap_or(crate::signal::Sent::Dropped)
    }
    pub(crate) fn set_trap(&self, trapno: u64, err: u64, cr2: u64) {
        *self.trap.lock() = [trapno, err, cr2];
    }
    pub(crate) fn trap(&self) -> [u64; 3] {
        *self.trap.lock()
    }
    pub(crate) fn set_restart(&self, r: Option<Restart>) {
        *self.restart.lock() = r;
    }
    /// Takes the restart block (`restart_syscall`; sigreturn drops it).
    pub fn take_restart(&self) -> Option<Restart> {
        self.restart.lock().take()
    }
    /// An interrupted sleep's restart block (clock.rs).
    pub fn set_sleep_restart(&self, deadline: u64, rmtp: u64) {
        self.set_restart(Some(Restart::Sleep { deadline, rmtp }));
    }
    /// Any restart block (the syscall layer's `set_restart_fn`).
    pub fn set_restart_block(&self, r: Restart) {
        self.set_restart(Some(r));
    }
    pub(crate) fn set_fault_msg(&self, n: crate::deliver::FaultNote) {
        // The old note (if any) is dropped outside the lock: its String frees heap memory.
        let old = self.fault_msg.lock().replace(n);
        drop(old);
    }
    pub(crate) fn take_fault_msg(&self) -> Option<crate::deliver::FaultNote> {
        self.fault_msg.lock().take()
    }
    /// A non-leader's execve takes the leader's id (linux-7.3.1/fs/exec.c:1010 `exchange_tids`).
    pub(crate) fn set_tid(&self, tid: u32) {
        self.tid.store(tid, Ordering::Release);
        if let Some(k) = self.kt.get() {
            k.set_user_ids(self.group.tgid, tid);
        }
    }
    pub fn kthread(&self) -> u64 {
        self.kthread.load(Ordering::Acquire)
    }
    pub fn group(&self) -> &Arc<Group> {
        &self.group
    }
    pub(crate) fn is_of(&self, g: &Group) -> bool {
        core::ptr::eq(&*self.group, g)
    }
    pub fn is_leader(&self) -> bool {
        self.tid() == self.group.tgid
    }
    pub fn exit_requested(&self) -> bool {
        self.exit_req.load(Ordering::Acquire)
    }
    /// Ends this thread alone (exit(2)); the loop stops after the syscall.
    pub fn exit_thread(&self, code: u32) {
        self.code.store(code & 0xFF, Ordering::Release);
        self.exit_req.store(true, Ordering::Release);
    }
    /// Its exit(2) code (the low 8 bits; 0 for a thread a group exit or signal ended).
    pub fn code(&self) -> u32 {
        self.code.load(Ordering::Acquire)
    }
    /// A sibling's execve ends it: interrupt it wherever it is.
    pub(crate) fn request_stop(&self) {
        self.exit_req.store(true, Ordering::Release);
        sched::kick_thread(self.kthread());
    }
    /// The run loop ends: the group ended or this thread was told to.
    pub fn should_stop(&self) -> bool {
        self.group.group_exited() || self.exit_requested()
    }
    pub fn cpu_ns(&self) -> u64 {
        self.kt.get().map_or(0, |k| k.runtime_ns())
    }
    /// The scheduler's thread that runs this one (None before it started).
    pub fn sched_thread(&self) -> Option<&Arc<sched::Thread>> {
        self.kt.get()
    }
    /// `do_sigaltstack` on this thread's alternate stack (`sp`: the caller's user stack pointer).
    pub fn sigaltstack(&self, new: Option<AltStack>, sp: u64) -> Result<AltStack, vfs::Errno> {
        self.alt.lock().change(new, sp)
    }
    pub fn alt_stack(&self) -> AltStack {
        *self.alt.lock()
    }
    pub(crate) fn set_alt_stack(&self, a: AltStack) {
        *self.alt.lock() = a;
    }
    /// execve forgets it (`begin_new_exec`).
    pub(crate) fn reset_alt_stack(&self) {
        self.set_alt_stack(AltStack::DISABLED);
    }
    pub(crate) fn wait_done(&self, ns: u64) -> bool {
        self.done.wait_timeout(ns)
    }
    pub(crate) fn complete_done(&self) {
        self.done.complete();
    }
    fn set_kthread(&self, id: u64, kt: Option<Arc<sched::Thread>>) {
        self.kthread.store(id, Ordering::Release);
        // Both callers (the spawner and the thread itself) name the same scheduler thread; the first one stays.
        if let Some(k) = kt {
            self.kt.get_or_init(|| k);
        }
    }
}

struct Tasks {
    by_tid: BTreeMap<u32, Arc<Thread>>,
}

static TASKS: SpinLock<Tasks> = SpinLock::named("proc.tasks", Tasks { by_tid: BTreeMap::new() });

/// The user thread the calling kernel thread runs (None in kernel threads, and once it left the table). Lock-free:
/// its scheduler thread names it.
pub fn current_thread() -> Option<Arc<Thread>> {
    sched::current_thread()?.user_thread()?.downcast::<Thread>().ok()
}

/// The live thread with id `tid` (tkill, tgkill, kill of a thread id).
pub fn find_thread(tid: u32) -> Option<Arc<Thread>> {
    TASKS.lock().by_tid.get(&tid).cloned()
}

/// Whether a live thread has id `id` (the id allocator skips them).
pub(crate) fn tid_in_use(id: u32) -> bool {
    TASKS.lock().by_tid.contains_key(&id)
}

/// How many user threads are registered (the leak ktest compares it with its start).
pub(crate) fn thread_total() -> usize {
    TASKS.lock().by_tid.len()
}

/// A new thread is known by its tid from now on.
fn register(t: &Arc<Thread>) {
    TASKS.lock().by_tid.insert(t.tid(), t.clone());
}

/// The thread leaves the table and its scheduler thread stops naming it (its end). SX-2: a thread that is not the
/// leader gives its numbers in the pid namespaces back (`release_task` of a non-leader); the leader's are the
/// process's, given back at the reap.
pub(crate) fn unregister(t: &Thread) {
    if let Some(k) = t.sched_thread() {
        k.user_thread_left();
    }
    let mut g = TASKS.lock();
    let mine = g.by_tid.get(&t.tid()).is_some_and(|x| core::ptr::eq(&**x, t));
    if mine {
        g.by_tid.remove(&t.tid());
    }
    drop(g);
    if mine && t.tid() != t.group.tgid {
        t.group.pid_ns.free(t.tid());
    }
}

/// execve by a non-leader: the thread takes the leader's id.
pub(crate) fn retid(t: &Arc<Thread>, tid: u32) {
    let mut g = TASKS.lock();
    let old = t.tid();
    if g.by_tid.get(&old).is_some_and(|x| Arc::ptr_eq(x, t)) {
        g.by_tid.remove(&old);
    }
    t.set_tid(tid);
    g.by_tid.insert(tid, t.clone());
    drop(g);
    // SX-2: its own numbers go (`exchange_tids` hands it the leader's).
    if old != tid {
        t.group.pid_ns.free(old);
    }
}

/// SC-5's thread exit protocol (Linux `mm_release`/`exit_robust_list`): walk the robust list at `robust_head`,
/// and when others still see the memory (`mm_shared`) zero the CLONE_CHILD_CLEARTID word and wake one waiter.
/// It must run in the ending thread with the image's address space loaded. `syscall::init` installs
/// `syscall::futex::exit_release` (`proc` sits below `syscall`).
pub type ExitRelease = fn(p: &Arc<Process>, tid: u32, robust_head: u64, clear_child_tid: u64, mm_shared: bool);

static EXIT_RELEASE: OnceRef<ExitRelease> = OnceRef::new();
static EXIT_RELEASE_SLOT: ksync::Once<ExitRelease> = ksync::Once::new();

/// Installed once by the `syscall` crate.
pub fn set_exit_release(f: ExitRelease) {
    let r: &'static ExitRelease = EXIT_RELEASE_SLOT.get_or_init(|| f);
    EXIT_RELEASE.set(r);
}

/// Linux `mm_release` for thread `t` leaving image `p`'s address space (its end, or an execve), in `t` itself
/// while that address space is loaded. Without SC's hook the tid word is still zeroed (a waiter that polls sees
/// it) but nobody is woken and no robust list is walked.
pub(crate) fn release_tid_words(t: &Thread, p: &Arc<Process>, others_see_it: bool) {
    let head = t.robust_list.swap(0, Ordering::AcqRel);
    let ctid = t.clear_child_tid.swap(0, Ordering::AcqRel);
    if head == 0 && ctid == 0 {
        return;
    }
    match EXIT_RELEASE.get() {
        Some(f) => f(p, t.vtid(), head, ctid, others_see_it),
        None => {
            if ctid != 0 && others_see_it {
                // A fault is ignored, as Linux's `put_user` there.
                let _ = p.mm.copy_to_user(ctid, &0u32.to_le_bytes());
            }
        }
    }
}

/// How a new thread enters user mode (`start`).
pub(crate) struct Start {
    pub(crate) ctx: UserContext,
    /// The creator's vector registers (fork and clone copy them, Linux `fpu_clone`).
    pub(crate) fpu: Option<RegDump>,
    /// Its selectors and TLS slots (AB-10a, `copy_thread`; None for a new program).
    pub(crate) segs: Option<hal::entry::segs::Snapshot>,
    /// CLONE_CHILD_SETTID's address in the new memory.
    pub(crate) child_settid: u64,
    /// The creator's kernel thread (fork and clone: its nice, policy and affinity go to the new thread before it
    /// runs user code, SC-6 `copy_attrs`; 0 for programs the kernel starts).
    pub(crate) attrs_from: u64,
}

/// Starts thread `t` of `p`'s group in user mode as `s` says. `creator`: the cloning thread when `t` joins its
/// group (CLONE_THREAD; SX-1 seccomp resync), else None.
pub(crate) fn start(p: &Arc<Process>, t: Arc<Thread>, s: Start, creator: Option<&Thread>) -> Result<(), SpawnError> {
    let Start { ctx, fpu, segs, child_settid, attrs_from } = s;
    p.group().add_thread(&t, creator)?;
    // Before the thread runs and before its creator returns: no call of either sees the table as one thread's.
    t.count_on(&p.fds);
    register(&t);
    let tc = t.clone();
    // SC-7a: the thread joins its process's group (the tgid), so an Interactive grant to the process (the
    // program in front, B4) reaches it from its first instruction.
    match sched::spawn_in_group(&p.name, p.group().class, p.pid as u64, move || run(tc, ctx, fpu, segs, child_settid, attrs_from != 0)) {
        Ok(h) => {
            // Only the thread itself names itself on its scheduler thread (in `run`): a spawner doing it could
            // name one that already ended. Kicks need only the id.
            t.set_kthread(h.id(), Some(h.thread().clone()));
            if attrs_from != 0 {
                // SC-6: nice, policy and affinity of the creator (Linux `sched_fork` + the mask `dup_task_struct`
                // copies) are the child's before fork/clone returns and before the child runs user code.
                if let Err(e) = sched::attr::copy_attrs(attrs_from, h.id()) {
                    klog::event!(Debug, "proc", "clone.attrs_lost", tid = t.tid(), from = attrs_from, error = alloc::format!("{e:?}").as_str());
                }
                // FS-12: the creator's I/O priority (Linux `__copy_io`).
                block::prio::inherit(attrs_from, h.id());
                t.attrs_ready.complete();
            }
            Ok(())
        }
        Err(_) => {
            unregister(&t);
            p.group().remove_thread(&t);
            t.uncount();
            Err(SpawnError::NoMemory)
        }
    }
}

fn run(t: Arc<Thread>, mut ctx: UserContext, fpu: Option<RegDump>, segs: Option<hal::entry::segs::Snapshot>, child_settid: u64, copied_attrs: bool) {
    let k = sched::current_id();
    if copied_attrs {
        // The creator completes it right after spawning this thread (bounded: it never waits for anything).
        let _ = t.attrs_ready.wait_timeout(1_000_000_000);
    }
    t.set_kthread(k, sched::current_thread());
    // SELFOPT-1: the ids a sample names this thread by (read lock-free in the sampling interrupt). From here on
    // `current_thread` finds it, until `unregister`.
    if let Some(s) = t.sched_thread() {
        s.set_user_ids(t.group.tgid, t.tid());
        let weak: alloc::sync::Weak<Thread> = Arc::downgrade(&t);
        s.set_user_thread(weak);
    }
    t.group.note_kthread(k);
    // Held at spawn: wait for `release` (or a kill). A Normal-class thread may wait for that (B4).
    t.group.wait_go();
    let Some(mut p) = t.group.image() else {
        crate::exit::thread_ends(&t);
        return;
    };
    p.mm.activate();
    if let Some(d) = &fpu {
        hal::xsave::load_user_regs(d);
    }
    // AB-10a: the creator's selectors and TLS slots, and the image's LDT, before the first instruction.
    hal::entry::segs::install(segs.unwrap_or_default(), Some(p.ldt.clone()));
    if child_settid != 0 {
        // Linux `schedule_tail`: in the child's own memory, a fault ignored.
        let _ = p.mm.copy_to_user(child_settid, &t.vtid().to_le_bytes());
    }
    // A thread that starts with something to do (a group stop it joined) does it before its first instruction
    // (Linux: `ret_from_fork` → `syscall_exit_to_user_mode`).
    crate::deliver::exit_to_user(&t, &mut ctx, None);
    // This thread's own run of faults on already valid pages (threads racing for a page never add up).
    let mut spurious = mm::fault::SpuriousRun::default();
    // PF-7: syscalls since the scheduler's housekeeping last ran on this path (`cond_resched`).
    let mut since_housekeeping = 0u32;
    while !t.should_stop() {
        // Interrupts stay on while the program runs (AB-1). `execute_or_stop` handles them and comes back here
        // (None) when the user-IRQ hook asks or none is installed: the loop condition sees an end, and AB-6's
        // delivery a signal.
        // SC-6: the time between the two marks is the program's user time, everything else system time.
        // INT-W19 (AB-15 CR 1): this thread's own scheduler thread, no Arc clone per mark.
        match t.sched_thread() {
            Some(k) => sched::cputime::user_enter_of(k),
            None => sched::cputime::user_enter(),
        }
        #[cfg(bitsos_fd_measure)]
        hal::entry::steps::mark(hal::entry::steps::ENTER);
        let r = ctx.execute_or_stop(true);
        #[cfg(bitsos_fd_measure)]
        hal::entry::steps::mark(hal::entry::steps::EXEC);
        match t.sched_thread() {
            Some(k) => {
                sched::cputime::user_exit_of(k);
                // SELFOPT-1: the program's part of a sample taken while this thread runs kernel code.
                k.note_user_regs(ctx.regs.rip, ctx.regs.rbp, ctx.regs.rsp);
            }
            None => sched::cputime::user_exit(),
        }
        #[cfg(bitsos_fd_measure)]
        hal::entry::steps::mark(hal::entry::steps::EXIT);
        let Some(reason) = r else {
            sched::cond_resched();
            crate::deliver::exit_to_user(&t, &mut ctx, None);
            continue;
        };
        match reason {
            ReturnReason::Syscall => {
                // The dispatcher delivers signals on the syscall's way out (it knows the restart answer).
                match crate::syscall_handler() {
                    Some(h) => h(&p, &t, &mut ctx),
                    None => ctx.set_syscall_return(-uapi::errno::ENOSYS),
                }
                #[cfg(bitsos_fd_measure)]
                hal::entry::steps::mark(hal::entry::steps::DISPATCH);
                // Read first: an atomic swap on every syscall is a locked instruction for an exec that is rare.
                if t.new_image.load(Ordering::Acquire)
                    && t.new_image.swap(false, Ordering::AcqRel)
                    && let Some(n) = t.group.image()
                {
                    p = n;
                }
                #[cfg(bitsos_fd_measure)]
                hal::entry::steps::mark(hal::entry::steps::NEW_IMAGE);
            }
            // AB-10a: `int 0x80`, the 32-bit TLS/LDT calls of Wine's WoW64 (everything else -ENOSYS).
            ReturnReason::Trap { vector: hal::entry::INT80_VECTOR, .. } => match crate::int80_handler() {
                Some(h) => h(&p, &t, &mut ctx),
                None => ctx.set_syscall_return(-uapi::errno::ENOSYS),
            },
            ReturnReason::Trap { vector: 14, error, cr2 } => {
                // MM-5a: a page the program may use but never touched gets its frame here.
                if let Err(why) = p.mm.handle_thread_fault(cr2, error, &mut spurious) {
                    crate::deliver::page_fault(&p, &t, &ctx, error, cr2, why);
                    crate::deliver::exit_to_user(&t, &mut ctx, None);
                }
            }
            ReturnReason::Trap { vector, error, .. } => {
                crate::deliver::trap(&p, &t, &ctx, vector, error);
                crate::deliver::exit_to_user(&t, &mut ctx, None);
            }
        }
        // SC-3: a program making syscalls gives way here. PF-7: the flags on each call; the clock, the heartbeat and
        // the housekeeping of `cond_resched` (three-quarters of its cost) every `HOUSEKEEP_EVERY` calls, bounded by the
        // tick when calls take long.
        since_housekeeping += 1;
        if since_housekeeping >= HOUSEKEEP_EVERY || sched::resched_wanted() {
            since_housekeeping = 0;
            sched::cond_resched();
        }
        #[cfg(bitsos_fd_measure)]
        hal::entry::steps::mark(hal::entry::steps::RESCHED);
        #[cfg(bitsos_fd_measure)]
        hal::entry::steps::mark(hal::entry::steps::EMPTY);
    }
    drop(p);
    crate::exit::thread_ends(&t);
}

/// See the run loop: at some 100 000 fast syscalls per 100 ms the slowest case is one look per 64 us.
const HOUSEKEEP_EVERY: u32 = 64;

/// Live threads whose group runs as `uid` (Linux counts RLIMIT_NPROC in tasks per real uid).
pub(crate) fn threads_of_uid(uid: u32) -> u64 {
    TASKS.lock().by_tid.values().filter(|t| t.group.real_uid() == uid).count() as u64
}
