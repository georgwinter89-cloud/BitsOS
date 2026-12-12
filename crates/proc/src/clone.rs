//! clone, clone3, fork and vfork (linux-7.3.1/kernel/fork.c `kernel_clone` :2730, `copy_process` :2022): a new
//! thread in the caller's group (CLONE_THREAD) or a new process with a copied (fork) or shared (CLONE_VM,
//! vfork) address space.
//!
//! L7-PROC: clone3's Linux 7 flags CLONE_AUTOREAP (reaped at its end, no signal), CLONE_NNP (no_new_privs on the
//! child) and CLONE_PIDFD_AUTOKILL (SIGKILL when the clone pidfd closes) with `copy_process`'s checks
//! (:2089-2117); CLONE_PIDFD with CLONE_THREAD gives a thread pidfd. CLONE_EMPTY_MNTNS is CLONE_NEWNS whose new
//! view holds a copy of the root mount alone (`ns::set::for_clone`, linux-7.3.1/fs/namespace.c:4420).
//!
//! SX-2: CLONE_NEWUSER, CLONE_NEWPID, CLONE_NEWNET, CLONE_NEWUTS and CLONE_NEWIPC make namespaces
//! (`ns::set::for_clone`); the child's pid lives in the new pid namespace and the caller gets the child's number
//! in its own.
//!
//! SX-3a: CLONE_NEWNS copies the caller's mount namespace (`ns::set`), and the child enters its own view before
//! its first file call (`ns::set::enter_child_view`).
//!
//! V2's limits, each refused with EINVAL and an event (Linux accepts them): cgroup and time namespaces
//! (`ns::set`; a kernel built without them answers EINVAL too), CLONE_INTO_CGROUP, and a CLONE_THREAD without
//! CLONE_FILES (the fd table belongs to the group's image; no libc asks for that). One approximation (plan/spec/abi.md
//! §3): CLONE_SIGHAND without CLONE_THREAD copies the actions instead of sharing them.
//! FS-16: the cwd, root and umask (`vfs::FsState`) are apart from the fd table as in Linux (`copy_fs` and
//! `copy_files`): CLONE_FS shares them, else the child gets a copy; a thread without CLONE_FS takes its own.

use crate::cred::{Cap, capable};
use crate::group::{Group, Ids};
use crate::task::{self, Thread};
use crate::{Exe, Process, Resources, SpawnError, make_image};
use alloc::sync::Arc;
use hal::entry::UserContext;
use uapi::ab::clone::*;
use uapi::ab::rlimit::RLIMIT_NPROC;
use uapi::errno::*;
use vfs::Errno;

klog::counter!(FORKS, "proc.forks");
klog::counter!(THREADS, "proc.threads_made");

/// Processes and threads made since boot, by clone and by the kernel's spawn (`/proc/stat` "processes", Linux
/// `total_forks`, which also counts the kernel's own threads).
pub fn forks_total() -> u64 {
    FORKS.get().saturating_add(THREADS.get()).saturating_add(crate::SPAWNED.get())
}

/// clone's arguments as `struct kernel_clone_args` (legacy clone and clone3 both fill it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloneArgs {
    /// Flags without the exit signal.
    pub flags: u64,
    pub exit_signal: u32,
    /// The child's stack pointer (0: the caller's).
    pub stack: u64,
    pub parent_tid: u64,
    pub child_tid: u64,
    pub tls: u64,
    pub pidfd: u64,
    /// clone3's set_tid: its first entry (the number in the child's own pid namespace) and how many were given
    /// (V2 honours one: the innermost level).
    pub set_tid: Option<i32>,
    pub set_tid_count: u64,
}

/// A fork past the RLIMIT_NPROC check takes the creator's PF_NPROC_EXCEEDED mark away, whether the rest of it
/// succeeds or not (kernel/fork.c:2194), after the child copied it (`dup_task_struct` :2143; `TaskPrctl::inherit`).
struct NprocMarkGoes<'a>(&'a Thread);

impl Drop for NprocMarkGoes<'_> {
    fn drop(&mut self) {
        self.0.prctl().set_nproc_exceeded(false);
    }
}

fn refuse(p: &Process, flags: u64, what: &'static str) -> Errno {
    klog::event!(Info, "proc", "clone.unsupported", pid = p.pid, flags = klog::Hex(flags), what = what);
    EINVAL
}

/// `copy_process`'s flag checks in Linux's order, then V2's limits.
fn check(p: &Process, a: &CloneArgs) -> Result<(), Errno> {
    let f = a.flags;
    if f & CLONE_PIDFD != 0 && f & CLONE_PARENT_SETTID != 0 && a.pidfd == a.parent_tid {
        return Err(EINVAL);
    }
    if f & (CLONE_NEWNS | CLONE_FS) == CLONE_NEWNS | CLONE_FS || f & (CLONE_NEWUSER | CLONE_FS) == CLONE_NEWUSER | CLONE_FS {
        return Err(EINVAL);
    }
    if f & CLONE_THREAD != 0 && f & CLONE_SIGHAND == 0 {
        return Err(EINVAL);
    }
    if f & CLONE_SIGHAND != 0 && f & CLONE_VM == 0 {
        return Err(EINVAL);
    }
    // Init and a pid namespace's init (SIGNAL_UNKILLABLE) must not make siblings: nobody would reap them.
    if f & CLONE_PARENT != 0 && (p.pid == 1 || p.is_ns_init()) {
        return Err(EINVAL);
    }
    // A thread stays in its group's pid and user namespace (also after an unshare(CLONE_NEWPID)).
    if f & CLONE_THREAD != 0 && (f & (CLONE_NEWUSER | CLONE_NEWPID) != 0 || !Arc::ptr_eq(&p.pid_ns, &p.nsset().pid_for_children)) {
        return Err(EINVAL);
    }
    if f & CLONE_PIDFD != 0 && f & CLONE_DETACHED != 0 {
        return Err(EINVAL);
    }
    if f & CLONE_AUTOREAP != 0 && (f & (CLONE_THREAD | CLONE_PARENT) != 0 || a.exit_signal != 0) {
        return Err(EINVAL);
    }
    if f & CLONE_PARENT != 0 && p.group().autoreap.load(core::sync::atomic::Ordering::Acquire) {
        return Err(EINVAL);
    }
    if f & CLONE_NNP != 0 && f & CLONE_THREAD != 0 {
        return Err(EINVAL);
    }
    if f & CLONE_PIDFD_AUTOKILL != 0 {
        if f & CLONE_PIDFD == 0 || f & CLONE_AUTOREAP == 0 || f & CLONE_THREAD != 0 {
            return Err(EINVAL);
        }
        // Without CLONE_NNP the child could gain privileges after it was spawned.
        if f & CLONE_NNP == 0 && !crate::cred::ns_capable(&p.cred(), &p.cred().user_ns, Cap::SysAdmin) {
            return Err(EPERM);
        }
    }

    if f & CLONE_INTO_CGROUP != 0 {
        return Err(refuse(p, f, "cgroups"));
    }
    if f & CLONE_THREAD != 0 && f & CLONE_FILES == 0 {
        return Err(refuse(p, f, "thread with its own files"));
    }
    Ok(())
}

/// The child's registers: the caller's at the syscall, rax = 0, its own stack and TLS when given.
fn child_context(ctx: &UserContext, a: &CloneArgs) -> Result<UserContext, Errno> {
    let mut c = *ctx;
    c.regs.rax = 0;
    c.stats = Default::default();
    if a.stack != 0 {
        c.regs.rsp = a.stack;
    }
    if a.flags & CLONE_SETTLS != 0 {
        // `do_arch_prctl_64(ARCH_SET_FS)`: a base at or above TASK_SIZE_MAX is EPERM.
        if a.tls >= hal::USER_TOP {
            return Err(EPERM);
        }
        c.fs_base = a.tls;
    }
    Ok(c)
}

/// clone/clone3/fork/vfork for thread `t` of image `p` at the registers `ctx`: the child's tid (its pid for a
/// new process). A vfork caller comes back once the child ran execve or ended.
pub fn clone(p: &Arc<Process>, t: &Arc<Thread>, ctx: &UserContext, a: &CloneArgs) -> Result<u32, Errno> {
    check(p, a)?;
    // `fatal_signal_pending`: a dying caller makes no children.
    if p.has_exited() {
        return Err(EINTR);
    }
    // RLIMIT_NPROC counts the real uid's tasks; exempt are the root user and CAP_SYS_RESOURCE/ADMIN
    // (`copy_process`, linux-7.3.1/kernel/fork.c:2189).
    let cred = p.cred();
    let exempt = cred.uid == 0 || capable(&cred, Cap::SysResource) || capable(&cred, Cap::SysAdmin);
    if !exempt && p.limits.get(RLIMIT_NPROC).is_some_and(|l| task::threads_of_uid(cred.uid) >= l.cur) {
        klog::event!(Info, "proc", "clone.nproc", pid = p.pid, uid = cred.uid);
        return Err(EAGAIN);
    }
    let _mark = NprocMarkGoes(t);
    // SX-2 (`copy_creds`, `copy_namespaces`): the child's credentials (a new user namespace first) and set;
    // a thread keeps the group's.
    let (child_cred, child_set) = if a.flags & CLONE_THREAD != 0 {
        (cred.clone(), None)
    } else {
        let c = if a.flags & CLONE_NEWUSER != 0 { Arc::new(crate::ns::set::new_user_cred(&cred, p.chrooted(t))?) } else { cred.clone() };
        let set = crate::ns::set::for_clone(p.pid, &p.nsset(), a.flags, &c, &p.pid_ns)?;
        (c, Some(set))
    };
    let target_ns = child_set.as_ref().map_or_else(|| p.pid_ns.clone(), |s| s.pid_for_children.clone());
    let want = wanted_tid(p, a, &target_ns)?;
    let cctx = child_context(ctx, a)?;
    // The caller's vector registers go to the child (Linux `fpu_clone`): a compiler may keep values in them
    // across the syscall instruction.
    let fpu = Some(hal::xsave::read_user_regs());
    // AB-10a (`copy_thread`): the caller's selectors and TLS slots; CLONE_SETTLS from 64-bit code gives FS 0.
    let segs = hal::entry::segs::snapshot(a.flags & CLONE_SETTLS != 0);
    let settid = if a.flags & CLONE_CHILD_SETTID != 0 { a.child_tid } else { 0 };
    let start = task::Start { ctx: cctx, fpu, segs: Some(segs), child_settid: settid, attrs_from: t.kthread() };
    if a.flags & CLONE_THREAD != 0 {
        return new_thread(p, t, a, want, start);
    }
    let set = child_set.unwrap_or_else(|| p.nsset());
    new_process(p, t, a, want, start, child_cred, set)
}

/// clone3's set_tid as Linux's `alloc_pid` checks it for the child's pid namespace `ns`: no more entries than
/// levels (and V2 honours one), 1..the namespace's pid_max, a running init unless it asks for 1, CAP_CHECKPOINT_RESTORE (or
/// CAP_SYS_ADMIN) in the namespace's user namespace (`checkpoint_restore_ns_capable`); EEXIST comes when the id
/// is taken.
fn wanted_tid(p: &Process, a: &CloneArgs, ns: &crate::ns::pid::PidNs) -> Result<Option<u32>, Errno> {
    if a.set_tid_count > ns.level as u64 + 1 {
        return Err(EINVAL);
    }
    let Some(t) = a.set_tid else { return Ok(None) };
    if t < 1 || t as u32 >= ns.pid_max() {
        return Err(EINVAL);
    }
    let reaper_runs = if ns.is_init() { crate::find(1).is_some_and(|i| !i.is_finished()) } else { ns.reaper() != 0 };
    if t != 1 && !reaper_runs {
        return Err(EINVAL);
    }
    let c = p.cred();
    let may = |user_ns: &crate::ns::user::UserNs| crate::cred::ns_capable(&c, user_ns, Cap::CheckpointRestore) || crate::cred::ns_capable(&c, user_ns, Cap::SysAdmin);
    if !may(&ns.user_ns) {
        return Err(EPERM);
    }
    if a.set_tid_count > 1 {
        // The next level out (`alloc_pid` walks outwards): EPERM without the capability there, as Linux; with it,
        // V2 refuses (desk decision: set_tid names the innermost level only).
        if ns.parent.as_ref().is_some_and(|o| !may(&o.user_ns)) {
            return Err(EPERM);
        }
        klog::event!(Info, "proc", "clone.unsupported", pid = p.pid, what = "set_tid for more than one pid namespace level");
        return Err(EINVAL);
    }
    Ok(Some(t as u32))
}

/// The new thread's alternate signal stack: the caller's, unless the child shares the memory without vfork
/// (`sas_ss_reset`, linux-7.3.1/kernel/fork.c:2385): two threads on one stack would overwrite each other.
fn child_alt_stack(t: &Thread, flags: u64) -> crate::signal::AltStack {
    if flags & CLONE_VM != 0 && flags & CLONE_VFORK == 0 { crate::signal::AltStack::DISABLED } else { t.alt_stack() }
}

fn new_thread(p: &Arc<Process>, t: &Thread, a: &CloneArgs, want: Option<u32>, start: task::Start) -> Result<u32, Errno> {
    let in_init = p.pid_ns.is_init();
    let tid = match want {
        Some(w) if in_init && (crate::find(w).is_some() || task::find_thread(w).is_some()) => return Err(EEXIST),
        Some(w) if in_init => w,
        _ if in_init => crate::new_tid().ok_or(EAGAIN)?,
        // SX-2: the id and its numbers in the group's pid namespaces together (set_tid names the innermost).
        _ => crate::new_tid_in(&p.pid_ns, want)?,
    };
    let vtid = p.vnr(tid);
    let th = Thread::new(tid, p.group());
    th.prctl().inherit(t.prctl());
    th.ipc().undo.inherit(&t.ipc().undo, a.flags & CLONE_SYSVSEM != 0);
    // FS-16 (`copy_fs`): CLONE_FS shares the creator's state (its own, or the image's); else a copy of it.
    th.set_own_fs(if a.flags & CLONE_FS != 0 { t.own_fs() } else { Some(Arc::new(t.fs(p).copy())) });
    th.set_alt_stack(child_alt_stack(t, a.flags));
    // AB-6: the creator's blocked mask (`dup_task_struct`), nothing pending.
    th.set_start_mask(t.blocked());
    if a.flags & CLONE_CHILD_CLEARTID != 0 {
        th.clear_child_tid.store(a.child_tid, core::sync::atomic::Ordering::Release);
    }
    // L7-PROC: CLONE_PIDFD with CLONE_THREAD: a PIDFD_THREAD pidfd of the new thread (`copy_process` :2356).
    let pidfd = if a.flags & CLONE_PIDFD != 0 {
        match reserve_pidfd(p, p, a.pidfd) {
            Ok(fd) => Some(fd),
            Err(e) => {
                p.pid_ns.free(tid);
                return Err(e);
            }
        }
    } else {
        None
    };
    // After the pidfd's number, before the start, as `new_process`: `kernel_clone` writes parent_tid only once
    // `copy_process` succeeded (linux-7.3.1/kernel/fork.c:2799), so a failed clone leaves it alone.
    if a.flags & CLONE_PARENT_SETTID != 0 {
        let _ = p.mm.copy_to_user(a.parent_tid, &vtid.to_le_bytes());
    }
    let held = th.clone();
    if let Err(e) = task::start(p, th, start, Some(t)) {
        if let Some(fd) = pidfd {
            p.fds.unreserve(fd);
        }
        p.pid_ns.free(tid);
        return Err(if e == SpawnError::NoMemory { EAGAIN } else { e.errno() });
    }
    if let Some(fd) = pidfd {
        p.fds.commit(fd, crate::pidfd::new_file(p.group(), Some((tid, Some(held))), false, false));
    }
    THREADS.inc();
    crate::perf_hook::fork(p.pid, tid, p.pid, t.tid());
    klog::event!(Debug, "proc", "clone.thread", pid = p.pid, tid = tid, flags = klog::Hex(a.flags));
    Ok(vtid)
}

/// `copy_process`'s CLONE_PIDFD step (linux-7.3.1/kernel/fork.c:2353): an fd of the caller's table reserved
/// (close-on-exec, `get_unused_fd_flags(O_RDWR | O_CLOEXEC)`) and its number written to the `int` at `uaddr`
/// (`put_user`). The file is published only once the child started (`fd_install` at the end of copy_process),
/// so a failed start only gives the reserved number back and nobody sees a pidfd of a child that never ran.
fn reserve_pidfd(p: &Process, child: &Process, uaddr: u64) -> Result<usize, Errno> {
    let fd = p.fds.reserve(0, true)?;
    if p.mm.copy_to_user(uaddr, &(fd as i32).to_le_bytes()).is_err() {
        p.fds.unreserve(fd);
        klog::event!(Info, "proc", "clone.pidfd_fault", pid = p.pid, child = child.pid);
        return Err(EFAULT);
    }
    Ok(fd)
}

fn new_process(p: &Arc<Process>, t: &Arc<Thread>, a: &CloneArgs, want: Option<u32>, start: task::Start, cred: Arc<crate::cred::Cred>, set: Arc<crate::ns::set::NsSet>) -> Result<u32, Errno> {
    let f = a.flags;
    let vm = f & CLONE_VM != 0;
    let vfork = f & CLONE_VFORK != 0;
    // MM-5b's copy-on-write fork (ENOMEM also when the overcommit policy refuses a VMA of the child, as Linux's `dup_mmap`).
    let mm = if vm { p.mm.clone() } else { Arc::new(p.mm.fork().map_err(|_| ENOMEM)?) };
    // AB-10a: the LDT belongs to the address space (`ldt_dup_context` copies it on fork).
    let ldt = if vm { p.ldt.clone() } else { p.ldt.fork_copy().ok_or(ENOMEM)? };
    // FS-16 (`copy_files`, `copy_fs`): the fd table and the cwd/root/umask are shared or copied independently;
    // the state is the calling thread's.
    let fds = if f & CLONE_FILES != 0 { p.fds.clone() } else { Arc::new(p.fds.duplicate()?) };
    let fs = if f & CLONE_FS != 0 { t.fs(p) } else { Arc::new(t.fs(p).copy()) };
    // SX-3a (`copy_mnt_ns` with the child's `new_fs`): a child in a new mount namespace starts in its view.
    crate::ns::set::enter_child_view(&set, &p.nsset(), &fs);
    let signals = crate::signal::SignalState::new(p.signals.with(|s| s.for_child(f & CLONE_CLEAR_SIGHAND != 0)));
    let limits = p.limits.copy();
    let parent_of_caller = f & CLONE_PARENT != 0;
    let creator = if parent_of_caller { 0 } else { t.tid() };
    // Copied before the table lock: argv can be long, and nothing waits on proc.table for a copy.
    let (name, path) = (p.name.clone(), p.path.clone());
    let mut argv = alloc::vec::Vec::new();
    argv.try_reserve(p.argv.len()).map_err(|_| ENOMEM)?;
    argv.extend(p.argv.iter().cloned());
    let (pgid, sid, ctty, ns) = (p.pgid(), p.sid(), p.ctty(), p.ns.clone());
    // AB-13: the child starts with the caller's credentials (`copy_creds`; shared until either changes them),
    // SX-2: or those of its new user namespace (`cred`).
    let child_pid_ns = set.pid_for_children.clone();
    let child = crate::insert_new(
        |pid, table| {
            // CLONE_PARENT: the caller's parent gets the child, which then reports with the caller's own exit
            // signal. Read under the table lock, where an ending parent reparents its children: either the
            // caller already carries its new parent, or the child is in the table when the reparenting runs.
            let (ppid, exit_signal) = if parent_of_caller { (p.ppid(), p.exit_signal()) } else { (p.pid, a.exit_signal) };
            // Belt and braces: a parent that is not a live entry any more gives the child to init (or the kernel),
            // reporting with SIGCHLD as a reparented child does.
            let (ppid, exit_signal) = if ppid == 0 || table.iter().any(|q| q.pid == ppid && !q.is_released()) {
                (ppid, exit_signal)
            } else {
                let init = table.iter().find(|q| q.pid == 1 && !q.is_released()).map_or(0, |i| i.pid);
                (init, if exit_signal != 0 { uapi::ab::signal::SIGCHLD } else { 0 })
            };
            let ids = Ids { tgid: pid, ppid, pgid, sid, session_leader: false, creator_tid: creator, cred: cred.clone(), pid_ns: child_pid_ns.clone(), nsset: set.clone() };
            let g = Group::new(ids, exit_signal, p.class, signals, limits, time::now_ns());
            g.set_ctty(ctty);
            // EINS-C: the assistant's tree goes with every child (CLONE_THREAD shares the group already).
            g.inherit_tree(p.group());
            let r = Resources { mm, ldt, fds, fs, ns, exec_user_ns: p.exec_user_ns.clone() };
            make_image(pid, Exe { name, path, argv, program: p.program, mcp: p.mcp }, &cred, r, g)
        },
        want,
        &child_pid_ns,
    )
    .map_err(|e| e.errno())?;
    child.group().set_image(&child);
    crate::itimer::watch_cpu_limit(child.group());
    // SX-2: a pid namespace's init is SIGNAL_UNKILLABLE (`copy_process`: `is_child_reaper`).
    if child.is_ns_init() {
        child.signals.raw(|s| s.unkillable = true);
        klog::event!(Info, "ns", "pid.init", inum = child_pid_ns.inum, pid = child.pid);
    }
    // The child's number as the caller names it (`pid_vnr`): its own pid namespace is the caller's or one below.
    let vpid = p.vnr(child.pid);
    child.mm_flags.copy_from(&p.mm_flags);
    // `dup_mm` copies `saved_auxv` with the rest of the mm.
    let aux = p.saved_auxv.lock().clone();
    *child.saved_auxv.lock() = aux;
    // AB-7a: the mm's layout and exe_file go with it; the child has not exec'd (PF_FORKNOEXEC).
    let info = p.image_info.lock().clone();
    *child.image_info.lock() = crate::procinfo::ImageInfo { forked: true, ..info };
    child.group().copy_oom_from(p.group());
    // AB-12 CLONE_PIDFD: after the child's fd table was chosen, so the pidfd is the caller's alone (and the
    // child's only when it shares the table); its number is stored before the child runs (EFAULT fails it), the
    // file published after task::start.
    let pidfd = if f & CLONE_PIDFD != 0 {
        match reserve_pidfd(p, &child, a.pidfd) {
            Ok(fd) => Some(fd),
            Err(e) => {
                drop(crate::remove(child.pid));
                return Err(e);
            }
        }
    } else {
        None
    };
    if f & CLONE_AUTOREAP != 0 {
        child.group().autoreap.store(true, core::sync::atomic::Ordering::Release);
    }
    child.release();
    let th = Thread::new(child.pid, child.group());
    th.prctl().inherit(t.prctl());
    // L7-PROC CLONE_NNP: `task_set_no_new_privs(p)` after the creator's state was copied.
    if f & CLONE_NNP != 0 {
        th.prctl().set_no_new_privs();
    }
    th.ipc().undo.inherit(&t.ipc().undo, f & CLONE_SYSVSEM != 0);
    // `set_cred_user_ns`: a new user namespace gives the full bounding set.
    if f & CLONE_NEWUSER != 0 {
        th.prctl().set_full_bset();
    }
    th.set_alt_stack(child_alt_stack(t, f));
    th.set_start_mask(t.blocked());
    if f & CLONE_CHILD_CLEARTID != 0 {
        th.clear_child_tid.store(a.child_tid, core::sync::atomic::Ordering::Release);
    }
    if f & CLONE_PARENT_SETTID != 0 {
        let _ = p.mm.copy_to_user(a.parent_tid, &vpid.to_le_bytes());
    }
    // FS-13: a forked child reads for its parent's preload session (Brave's zygote children). Before the start
    // (FS-15 AB-1): once running, the child may fault in pages on another CPU, and those belong to the session.
    vfs::preload::forked(p.pid, child.pid);
    vfs::access::forked(p.pid, p.uid, child.pid);
    if let Err(e) = task::start(&child, th, start, None) {
        klog::event!(Warn, "proc", "clone.no_thread", pid = p.pid, child = child.pid);
        if let Some(fd) = pidfd {
            p.fds.unreserve(fd);
        }
        vfs::preload::exited(child.pid);
        drop(crate::remove(child.pid));
        return Err(if e == SpawnError::NoMemory { EAGAIN } else { e.errno() });
    }
    if let Some(fd) = pidfd {
        p.fds.commit(fd, crate::pidfd::new_file(child.group(), None, false, f & CLONE_PIDFD_AUTOKILL != 0));
    }
    FORKS.inc();
    crate::perf_hook::fork(child.pid, child.pid, p.pid, t.tid());
    klog::event!(Info, "proc", "fork", pid = p.pid, child = child.pid, flags = klog::Hex(f), kind = if vfork { "vfork" } else if vm { "clone_vm" } else { "fork" });
    if vfork {
        // Linux `wait_for_vfork_done`: killable; the child's execve or end completes it.
        let g = child.group().clone();
        drop(child);
        while !g.vfork_done.wait_timeout(100_000_000) {
            if p.has_exited() {
                break;
            }
        }
        return Ok(vpid);
    }
    Ok(vpid)
}
