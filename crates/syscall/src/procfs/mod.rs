//! AB-7a: the per-process part of /proc (moved here from FS-2's `vfs-sys/src/procpid.rs`, content providers
//! belong to their owners): `/proc/self`, `/proc/thread-self`, `/proc/<pid>` and `/proc/<pid>/task/<tid>` with
//! the files of linux-7.3.1/fs/proc/base.c:3282 `tgid_base_stuff`/:3641 `tid_base_stuff` that programs read (in the
//! table's order): task, fd, fdinfo, environ, auxv, status, personality, limits, comm, cmdline, stat, statm,
//! maps, mem, cwd, root, exe, mounts, mountinfo, smaps, smaps_rollup, pagemap, cgroup, oom_score, oom_score_adj.
//! The framework is FS's `vfs::synth`.
//!
//! A directory holds its thread group weakly (`Weak<Group>`; the image is asked for at each read, so an execve
//! or the leader's end never orphans it); an ended and reaped process answers ESRCH. Access to another
//! process's memory (environ, auxv, maps, smaps, smaps_rollup, fdinfo, the exe/cwd/root links) follows
//! `ptrace_may_access(PTRACE_MODE_READ)`: the same thread group, root, or the same uid while dumpable.
//!
//! AB-7b: the system-wide files: `system` (/proc/{meminfo,stat,uptime,loadavg,version,filesystems}),
//! `cpuinfo`, `sysctl` (/proc/sys/kernel, /proc/sys/vm/overcommit_memory), `sysfs` with `sys_cpu` and
//! `sys_net` (/sys/devices/system/cpu, /sys/class/net); `attr::Live` is their text-at-open file.

mod attr;
mod buddyinfo;
mod cpuinfo;
mod fd;
mod locks;
mod maps;
mod mem;
mod mounts;
mod ns;
mod overcommit;
mod pagemap;
mod pagemap_ktests;
mod pagetypeinfo;
mod power_supply;
mod stat;
mod sys_block;
mod sys_class_block;
mod sys_cache;
mod sys_cpu;
mod sys_cpufreq;
mod sys_dmi;
mod sys_net;
mod sys_usb;
mod sysctl;
mod sysv;
mod sysfs;
mod system;
mod text;
mod tree;
mod vmstat;
#[cfg(test)]
mod tests;

use alloc::format;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use proc::ns::pid::PidNs;
use proc::{Group, Process, Thread};
use uapi::errno::*;
use vfs::synth::{DirSource, FileSource, MagicLink, SynthEntry};
use vfs::{Cred, Errno};

/// Listing positions in /proc: "self", "thread-self", "mounts", then the processes by pid.
const SELF_COOKIE: u64 = 1;
const THREAD_SELF_COOKIE: u64 = 2;
const MOUNTS_COOKIE: u64 = 3;
const PID_COOKIE: u64 = 16;

/// The process part of one proc instance: the pid namespace it was mounted in (SX-3b; the boot /proc has the
/// initial one). Directory names, `self`, `thread-self` and the ids inside are that namespace's numbers
/// (linux-7.3.1/fs/proc/base.c:3474 `proc_pid_lookup`/:3557 `proc_pid_readdir` with `proc_pid_ns(sb)`).
struct PidRoot {
    ns: Arc<PidNs>,
}

fn pid_dir(ns: &Arc<PidNs>, g: &Arc<Group>, p: &Process, tid: u32) -> Option<SynthEntry> {
    let nr = ns.nr(tid)?;
    let t = Target { g: Arc::downgrade(g), tgid: g.tgid, tid, whole: true, ns: ns.clone() };
    Some(owned(SynthEntry::dir(&format!("{nr}"), Arc::new(PidDir(t))), p, true).cookie(PID_COOKIE + nr as u64).immutable())
}

/// `/proc/self` (linux-7.3.1/fs/proc/self.c:11): the reader's pid in the instance's namespace; missing for a reader
/// the namespace does not number (Linux: the link reads ENOENT) and for kernel threads.
fn self_link(ns: &PidNs) -> Option<SynthEntry> {
    let nr = ns.nr(proc::current()?.pid)?;
    Some(SynthEntry::link("self", &format!("{nr}")).cookie(SELF_COOKIE))
}

/// `/proc/thread-self` (linux-7.3.1/fs/proc/thread_self.c:11): `<pid>/task/<tid>` of the reader.
fn thread_self_link(ns: &PidNs) -> Option<SynthEntry> {
    let t = proc::current_thread()?;
    let (tgid, tid) = (ns.nr(t.group().tgid)?, ns.nr(t.tid())?);
    Some(SynthEntry::link("thread-self", &format!("{tgid}/task/{tid}")).cookie(THREAD_SELF_COOKIE))
}

/// `/proc/mounts` -> `self/mounts` (linux-7.3.1/fs/proc/root.c:383 `proc_symlink("mounts", NULL, "self/mounts")`),
/// there for every reader (a kernel thread's lookup through it fails at `self`).
fn mounts_link() -> SynthEntry {
    SynthEntry::link("mounts", "self/mounts").cookie(MOUNTS_COOKIE)
}

impl DirSource for PidRoot {
    fn entries(&self) -> Result<Vec<SynthEntry>, Errno> {
        let mut out = Vec::new();
        out.extend(self_link(&self.ns));
        out.extend(thread_self_link(&self.ns));
        out.push(mounts_link());
        let mut ps: Vec<(u32, Arc<Process>)> = if self.ns.is_init() {
            proc::processes().into_iter().map(|p| (p.pid, p)).collect()
        } else {
            // The namespace's members (and those of namespaces below it); a member that is a thread is shown
            // through its group only.
            self.ns.try_members()?.into_iter().filter_map(|id| proc::find(id).filter(|p| p.pid == id)).filter_map(|p| Some((self.ns.nr(p.pid)?, p))).collect()
        };
        // proc's table is in creation order, which is pid order until pids wrap: the stable sort is one pass then.
        ps.sort_by_key(|(nr, _)| *nr);
        out.extend(ps.iter().filter_map(|(_, p)| pid_dir(&self.ns, p.group(), p, p.pid)));
        Ok(out)
    }
    /// SX-3b: a proc mount in another pid namespace (`vfs::proc_instance`) shows that namespace's numbers.
    fn for_pid_ns(&self, ns: &Arc<dyn core::any::Any + Send + Sync>) -> Option<Arc<dyn DirSource>> {
        let ns = ns.clone().downcast::<PidNs>().ok()?;
        Some(Arc::new(PidRoot { ns }))
    }
    fn lookup(&self, name: &[u8]) -> Result<Option<SynthEntry>, Errno> {
        match name {
            // Kernel threads have no process: both links are missing for them.
            b"self" => return Ok(self_link(&self.ns)),
            b"thread-self" => return Ok(thread_self_link(&self.ns)),
            b"mounts" => return Ok(Some(mounts_link())),
            _ => {}
        }
        let Some(nr) = vfs::synth::name_to_int(name) else { return Ok(None) };
        let Some(id) = self.ns.id(nr) else { return Ok(None) };
        if let Some(p) = proc::find(id) {
            return Ok(pid_dir(&self.ns, p.group(), &p, id));
        }
        // `proc_pid_lookup` finds any task: a thread's id names a (hidden) directory of its group.
        Ok(proc::find_thread(id).and_then(|t| {
            let g = t.group().clone();
            let p = g.image()?;
            pid_dir(&self.ns, &g, &p, id)
        }))
    }
}

fn pid_root() -> Arc<dyn DirSource> {
    Arc::new(PidRoot { ns: proc::ns::pid::init_pid_ns().clone() })
}
vfs::procdir!("/proc", pid_root);

/// Whose files a directory shows: the thread group, and the thread (`tid`; the leader's id for /proc/<pid>).
/// `whole`: the process view (/proc/<pid>: CPU times summed, `task/` present), else one thread's.
#[derive(Clone)]
pub(super) struct Target {
    g: Weak<Group>,
    tgid: u32,
    tid: u32,
    whole: bool,
    /// SX-3b: the pid namespace of the proc instance the directory is in (its numbers are shown).
    ns: Arc<PidNs>,
}

impl Target {
    /// Global id `id` as the instance's namespace numbers it (0: not visible there).
    fn nr(&self, id: u32) -> u32 {
        self.ns.nr(id).unwrap_or(0)
    }
    fn group(&self) -> Result<Arc<Group>, Errno> {
        self.g.upgrade().ok_or(ESRCH)
    }
    /// The group and its current image (ESRCH once reaped).
    fn live(&self) -> Result<(Arc<Group>, Arc<Process>), Errno> {
        let g = self.group()?;
        let p = g.image().ok_or(ESRCH)?;
        Ok((g, p))
    }
    /// The thread the view is about (None: it ended; for the whole view, the leader has ended).
    fn thread(&self, g: &Group) -> Option<Arc<Thread>> {
        g.threads().into_iter().find(|t| t.tid() == self.tid)
    }
}

/// AB-13: who owns a process's /proc entries (linux-7.3.1/fs/proc/base.c:1862 `task_dump_owner`): its euid and egid;
/// a file (not the r-x pid/tid directories) of a process that is not dumpable, ended or not (the dumpable flag is
/// the image's, Linux's `task_exec_state`), belongs to the root of the user namespace of its execve
/// (`exec_user_ns`; global root when that namespace maps no 0).
pub(super) fn owned(e: SynthEntry, p: &Process, dir: bool) -> SynthEntry {
    if !dir && p.mm_flags.dumpable() != 1 {
        use proc::ns::user::MapKind;
        let ns = &p.exec_user_ns;
        return e.owner(ns.to_kernel(MapKind::Uid, 0).unwrap_or(0), ns.to_kernel(MapKind::Gid, 0).unwrap_or(0));
    }
    let c = p.cred();
    e.owner(c.euid, c.egid)
}

/// `ptrace_may_access(task, PTRACE_MODE_READ_FSCREDS)` for the reader (`Process::may_ptrace`, AB-13). Kernel
/// readers (ktests, MCP) may.
pub(super) fn may_read_mm(p: &Process) -> bool {
    proc::current().is_none_or(|me| me.may_ptrace(p, true))
}

/// `mm_access(task, PTRACE_MODE_ATTACH_FSCREDS)` for `/proc/<pid>/mem` (linux-7.3.1/fs/proc/base.c:855): its own
/// memory, else ptrace access with Yama (`Process::may_attach`, RV-2). Kernel readers (ktests, MCP) may.
pub(super) fn may_attach_mm(p: &Process) -> bool {
    proc::current().is_none_or(|me| Arc::ptr_eq(&me.mm, &p.mm) || me.may_attach(p, true))
}

/// The reader's mount view (paths in links and maps are shown relative to the reader's root, as `d_path`).
pub(super) fn reader_ns() -> Arc<vfs::MountNs> {
    proc::current().map_or_else(vfs::root_ns, |me| me.mount_ns())
}

/// SELFOPT-1: `/proc/<pid>/maps` of `p`, for the perf events' MMAP2 records of a new image or a new mapping.
pub(crate) fn maps_of(p: &Process) -> alloc::string::String {
    maps::render_maps(p.group(), p)
}

/// SYS-K: `/proc/<pid>/io`'s seven lines (base.c:3031).
pub(super) fn io_text(c: sched::ioac::IoCounts) -> alloc::string::String {
    format!(
        "rchar: {}\nwchar: {}\nsyscr: {}\nsyscw: {}\nread_bytes: {}\nwrite_bytes: {}\ncancelled_write_bytes: {}\n",
        c.rchar, c.wchar, c.syscr, c.syscw, c.read_bytes, c.write_bytes, c.cancelled_write_bytes
    )
}

/// SYS-K: see `sys_usb::busnum`.
pub(crate) fn usb_busnum(host: &str, s: usb_core::speed::Speed) -> u32 {
    sys_usb::busnum(host, s)
}

pub(super) fn d_path(path: &vfs::Path) -> Vec<u8> {
    let ns = reader_ns();
    // SX-2: relative to the reader's root (chroot), as `d_path` with `current->fs->root`.
    let root = proc::current_fs().and_then(|fs| fs.root()).unwrap_or_else(|| ns.root_path());
    ns.d_path(&root, path)
}

/// One file of a process directory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum What {
    Environ,
    Auxv,
    Status,
    Limits,
    Comm,
    Cmdline,
    Stat,
    Statm,
    Maps,
    Mounts,
    MountInfo,
    Smaps,
    SmapsRollup,
    OomScore,
    OomScoreAdj,
    Personality,
    Cgroup,
    /// SYS-K: `io` (base.c:3002 `do_io_accounting`).
    Io,
    /// EINS-C: `bitsos_tree` (BitsOS's own, `tree.rs`).
    Tree,
}

#[derive(Clone, Copy)]
enum Item {
    Task,
    Fd,
    FdInfo,
    /// SX-2: `ns/` and the user namespace files.
    Ns,
    /// INT-W21 (NW-12 CR 2): `net/`, the task's network namespace as the reader sees it.
    Net,
    IdMap(ns::MapWhich),
    Link(LinkKind),
    File(What, u32),
    Mem,
    /// L7-RESTE: `pagemap`, read live like `mem`.
    Pagemap,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkKind {
    Cwd,
    Root,
    Exe,
}

/// `tgid_base_stuff`'s order (the subset V2 has); `task` only in the process view.
const ITEMS: [(&str, Item); 33] = [
    ("task", Item::Task),
    ("fd", Item::Fd),
    ("fdinfo", Item::FdInfo),
    ("ns", Item::Ns),
    ("net", Item::Net),
    ("environ", Item::File(What::Environ, 0o400)),
    ("auxv", Item::File(What::Auxv, 0o400)),
    ("status", Item::File(What::Status, 0o444)),
    ("personality", Item::File(What::Personality, 0o400)),
    ("limits", Item::File(What::Limits, 0o444)),
    ("comm", Item::File(What::Comm, 0o644)),
    ("cmdline", Item::File(What::Cmdline, 0o444)),
    ("stat", Item::File(What::Stat, 0o444)),
    ("statm", Item::File(What::Statm, 0o444)),
    ("maps", Item::File(What::Maps, 0o444)),
    ("mem", Item::Mem),
    ("cwd", Item::Link(LinkKind::Cwd)),
    ("root", Item::Link(LinkKind::Root)),
    ("exe", Item::Link(LinkKind::Exe)),
    ("mounts", Item::File(What::Mounts, 0o444)),
    ("mountinfo", Item::File(What::MountInfo, 0o444)),
    ("smaps", Item::File(What::Smaps, 0o444)),
    ("smaps_rollup", Item::File(What::SmapsRollup, 0o444)),
    ("pagemap", Item::Pagemap),
    ("cgroup", Item::File(What::Cgroup, 0o444)),
    ("oom_score", Item::File(What::OomScore, 0o444)),
    ("oom_score_adj", Item::File(What::OomScoreAdj, 0o644)),
    // -r-------- (`ONE("io", S_IRUSR, ..)`, base.c:3366).
    ("io", Item::File(What::Io, 0o400)),
    ("uid_map", Item::IdMap(ns::MapWhich::Map(proc::ns::user::MapKind::Uid))),
    ("gid_map", Item::IdMap(ns::MapWhich::Map(proc::ns::user::MapKind::Gid))),
    ("projid_map", Item::IdMap(ns::MapWhich::Map(proc::ns::user::MapKind::Projid))),
    ("setgroups", Item::IdMap(ns::MapWhich::Setgroups)),
    // EINS-C: BitsOS's own, last (Linux has no such file); looked up by name only, never listed (`dir_entries`).
    ("bitsos_tree", Item::File(What::Tree, 0o644)),
];

fn make_entry(t: &Target, p: &Arc<Process>, i: usize, name: &str, item: Item) -> Option<SynthEntry> {
    let own = |e: SynthEntry| owned(e, p, false).cookie(i as u64 + 1);
    Some(match item {
        Item::Task if !t.whole => return None,
        Item::Task => own(SynthEntry::dir(name, Arc::new(TaskDir(t.clone())))),
        Item::Fd => {
            // dr-x------ for the owner: one magic link per open fd (FS-10).
            let mut e = own(SynthEntry::dir(name, Arc::new(fd::FdDir(t.clone()))));
            e.perm = 0o500;
            e
        }
        Item::FdInfo => {
            // `proc_fdinfo_permission`: ptrace READ access, else EACCES at the open (`DirSource::may_open`) and
            // at a lookup inside; the mode stays r-x for everyone, as Linux shows it.
            own(SynthEntry::dir(name, Arc::new(fd::FdInfoDir(t.clone()))))
        }
        Item::Ns => {
            // dr-x--x--x (`DIR("ns", S_IRUSR|S_IXUGO, ..)`).
            let mut e = own(SynthEntry::dir(name, Arc::new(ns::NsDir(t.clone()))));
            e.perm = 0o511;
            e
        }
        Item::Net => {
            // dr-xr-xr-x (`DIR("net", S_IRUGO|S_IXUGO, ..)`, linux-7.3.1/fs/proc/base.c:3289; `proc_tgid_net_lookup`
            // takes the task's namespace). The files show uids as the reader names them, as /proc/net does.
            let net = p.nsset().net.view.clone();
            let ids = net::procnet::Reader::current().ids;
            let mut e = own(SynthEntry::dir(name, net::procnet::dir_of(net::procnet::Reader { net, ids })));
            e.perm = 0o555;
            e
        }
        Item::IdMap(w) => own(SynthEntry::file(name, 0o644, Arc::new(ns::MapFile::new(t.clone(), w)))),
        Item::Link(k) => own(link_entry(t, p, name, k)),
        Item::Mem => own(SynthEntry::file(name, 0o600, Arc::new(mem::Mem(t.clone())))),
        // -r-------- (`REG("pagemap", S_IRUSR, ..)`, base.c:3325).
        Item::Pagemap => own(SynthEntry::file(name, 0o400, Arc::new(pagemap::Pagemap(t.clone())))),
        Item::File(what, perm) => own(SynthEntry::file(name, perm, Arc::new(PidFile { t: t.clone(), what }))),
    })
}

/// `proc_pid_get_link`/`proc_pid_readlink`: a magic link to the place itself; a reader without access gets
/// EACCES from readlink (`MagicLink::may_read`) and when following, while lstat works as on Linux; a zombie's
/// link leads nowhere (ENOENT).
fn link_entry(t: &Target, p: &Arc<Process>, name: &str, k: LinkKind) -> SynthEntry {
    let to = LinkTo { t: t.clone(), k };
    let text = match to.place() {
        Ok(path) => d_path(&path),
        // An image started from memory (ktests) has no file: its exe stays the name it was started as.
        Err(ENOENT) if k == LinkKind::Exe && !p.is_finished() => return SynthEntry::link(name, &p.path),
        Err(_) => Vec::new(),
    };
    SynthEntry::magic(name, 0o777, text, Arc::new(to))
}

struct LinkTo {
    t: Target,
    k: LinkKind,
}

impl LinkTo {
    fn place(&self) -> Result<vfs::Path, Errno> {
        let (g, p) = self.t.live().map_err(|_| ENOENT)?;
        if !may_read_mm(&p) {
            return Err(EACCES);
        }
        if p.is_finished() {
            return Err(ENOENT);
        }
        match self.k {
            // FS-16: the viewed thread's state (`get_task_root`/`get_fs_pwd` of the task).
            LinkKind::Cwd => Ok(self.t.thread(&g).map_or_else(|| p.fs(), |t| t.fs(&p)).cwd().unwrap_or_else(|| p.mount_ns().root_path())),
            LinkKind::Root => Ok(self.t.thread(&g).map_or_else(|| p.fs(), |t| t.fs(&p)).root().unwrap_or_else(|| p.mount_ns().root_path())),
            LinkKind::Exe => p.image_info.lock().exe.clone().ok_or(ENOENT),
        }
    }
}

impl MagicLink for LinkTo {
    fn target(&self) -> Result<vfs::Path, Errno> {
        self.place()
    }
    fn may_read(&self) -> Result<(), Errno> {
        self.place().map(|_| ())
    }
}

fn dir_entries(t: &Target) -> Result<Vec<SynthEntry>, Errno> {
    let (g, p) = t.live()?;
    if !t.whole && t.thread(&g).is_none() {
        return Err(ESRCH);
    }
    // EINS-C: `bitsos_tree` is found by its name but not listed, so a listing stays Linux's to the byte.
    Ok(ITEMS.iter().enumerate().filter(|(_, (_, it))| !matches!(it, Item::File(What::Tree, _))).filter_map(|(i, (n, it))| make_entry(t, &p, i, n, *it)).collect())
}

fn dir_lookup(t: &Target, name: &[u8]) -> Result<Option<SynthEntry>, Errno> {
    let (g, p) = t.live()?;
    if !t.whole && t.thread(&g).is_none() {
        return Err(ESRCH);
    }
    Ok(ITEMS.iter().enumerate().find(|(_, (n, _))| n.as_bytes() == name).and_then(|(i, (n, it))| make_entry(t, &p, i, n, *it)))
}

/// `pid_entry_nlink` (linux-7.3.1/fs/proc/base.c:194-207): the links stat adds for the table's directories
/// (`/proc/<pid>` base.c:3468, `/proc/<pid>/task/<tid>` base.c:3779, counted at :3988-3989; `task` only in the process
/// view).
fn dir_items(whole: bool) -> u32 {
    ITEMS.iter().filter(|(_, it)| matches!(it, Item::Fd | Item::FdInfo | Item::Ns | Item::Net) || (whole && matches!(it, Item::Task))).count() as u32
}

/// `/proc/<pid>`.
struct PidDir(Target);

impl DirSource for PidDir {
    fn extra_nlink(&self) -> u32 {
        dir_items(self.0.whole)
    }
    fn entries(&self) -> Result<Vec<SynthEntry>, Errno> {
        dir_entries(&self.0)
    }
    fn lookup(&self, name: &[u8]) -> Result<Option<SynthEntry>, Errno> {
        dir_lookup(&self.0, name)
    }
}

/// `/proc/<pid>/task`: one directory per live thread, in tid order.
struct TaskDir(Target);

impl TaskDir {
    fn entry(&self, p: &Process, tid: u32) -> SynthEntry {
        let nr = self.0.nr(tid);
        let t = Target { g: self.0.g.clone(), tgid: self.0.tgid, tid, whole: false, ns: self.0.ns.clone() };
        owned(SynthEntry::dir(&format!("{nr}"), Arc::new(TidDir(t))), p, true).cookie(nr as u64 + 1).immutable()
    }
}

impl DirSource for TaskDir {
    fn extra_nlink(&self) -> u32 {
        self.0.live().map(|(g, _)| g.threads().len() as u32).unwrap_or(0)
    }
    fn entries(&self) -> Result<Vec<SynthEntry>, Errno> {
        let (g, p) = self.0.live()?;
        let mut tids: Vec<(u32, u32)> = g.threads().iter().filter_map(|t| Some((self.0.ns.nr(t.tid())?, t.tid()))).collect();
        tids.sort_unstable();
        Ok(tids.into_iter().map(|(_, tid)| self.entry(&p, tid)).collect())
    }
    fn lookup(&self, name: &[u8]) -> Result<Option<SynthEntry>, Errno> {
        let (g, p) = self.0.live()?;
        let Some(tid) = vfs::synth::name_to_int(name).and_then(|nr| self.0.ns.id(nr)) else { return Ok(None) };
        Ok(g.threads().iter().any(|t| t.tid() == tid).then(|| self.entry(&p, tid)))
    }
}

/// `/proc/<pid>/task/<tid>`.
struct TidDir(Target);

impl DirSource for TidDir {
    fn extra_nlink(&self) -> u32 {
        dir_items(self.0.whole)
    }
    fn entries(&self) -> Result<Vec<SynthEntry>, Errno> {
        dir_entries(&self.0)
    }
    fn lookup(&self, name: &[u8]) -> Result<Option<SynthEntry>, Errno> {
        dir_lookup(&self.0, name)
    }
}

struct PidFile {
    t: Target,
    what: What,
}

impl PidFile {
    /// The files whose open binds the memory it saw (`proc_mem_open` in environ_open, auxv_open, proc_maps_open).
    fn binds_mm(&self) -> bool {
        matches!(self.what, What::Environ | What::Auxv | What::Maps | What::Smaps | What::SmapsRollup)
    }

    /// The file's text from the image `p` of group `g`, looked up once by the caller.
    fn render_of(&self, g: &Arc<Group>, p: &Arc<Process>) -> Result<Vec<u8>, Errno> {
        let th = self.t.thread(g);
        let t = &self.t;
        Ok(match self.what {
            What::Stat => stat::render_stat(t, g, p, th.as_deref(), may_read_mm(p)).into_bytes(),
            What::Status => stat::render_status(t, g, p, th.as_deref()).into_bytes(),
            What::Statm => stat::render_statm(g, p).into_bytes(),
            What::Maps => maps::render_maps(g, p).into_bytes(),
            What::Smaps => maps::render_smaps(g, p)?.into_bytes(),
            What::SmapsRollup => maps::render_smaps_rollup(g, p).into_bytes(),
            What::Comm => {
                let mut c = stat::comm_of(p, th.as_deref()).into_bytes();
                c.push(b'\n');
                c
            }
            What::Cmdline => text::cmdline(g, p)?,
            What::Environ => text::environ(g, p)?,
            What::Auxv => text::auxv(g, p),
            What::Limits => text::render_limits(g).into_bytes(),
            What::OomScore => format!("{}\n", text::oom_score(g, p)).into_bytes(),
            What::OomScoreAdj => format!("{}\n", g.oom_score_adj()).into_bytes(),
            What::Mounts => mounts::render(p, false).into_bytes(),
            What::MountInfo => mounts::render(p, true).into_bytes(),
            // `proc_pid_personality` of the thread (kernel/exec_domain.c).
            What::Personality => {
                // `lock_trace` (linux-7.3.1/fs/proc/base.c:445): an attach-mode check with Yama, at the read.
                if !proc::current().is_none_or(|me| me.may_attach(p, true)) {
                    return Err(EPERM);
                }
                format!("{:08x}\n", th.as_ref().map_or(0, |t| t.prctl().personality())).into_bytes()
            }
            // `proc_cgroup_show` with only the unified hierarchy and no cgroups made: the root cgroup.
            What::Cgroup => b"0::/\n".to_vec(),
            // `ptrace_may_access` again at the read, as Linux checks there (the opener may have lost it).
            What::Io if !may_read_mm(p) => return Err(EACCES),
            What::Tree => tree::render(g),
            What::Io => io_text(if t.whole { g.io_counts() } else { th.as_ref().and_then(|t| sched::ioac::of_thread(t.kthread())).unwrap_or_default() }).into_bytes(),
        })
    }
}

/// One open of a file that binds the memory (`PidFile::binds_mm`): after the target's execve it shows nothing, so a
/// descriptor opened before a set-uid exec never shows the set-uid image's environment or layout (STB). The image's
/// own data (saved auxv, environment range) is read from the one image looked up for the read, and only while that
/// image still owns the bound memory.
///
/// V2's own rule, unlike Linux: Linux reads the mm bound at open for as long as that mm lives (`mmget_not_zero` in
/// `m_start`, `environ_read`; `auxv_read` even reads a dead mm's saved auxv), so a vfork parent that keeps the old
/// mm still shows through a child's handle after the child's exec, and auxv shows the old image's. V2 keeps the
/// saved auxv and the environment range on the image (`Process`), not on its memory, and the old image is gone
/// after the exec: these files show nothing then, while `/proc/<pid>/mem` (which needs only the memory) still reads
/// a memory that lives on in a vfork parent, as Linux does.
struct BoundFile {
    f: PidFile,
    mm: Weak<mm::AddressSpace>,
}

impl FileSource for BoundFile {
    fn render(&self, _who: Cred) -> Result<Vec<u8>, Errno> {
        let (g, p) = self.f.t.live()?;
        if !core::ptr::eq(self.mm.as_ptr(), Arc::as_ptr(&p.mm)) {
            return Ok(Vec::new());
        }
        self.f.render_of(&g, &p)
    }
    fn write(&self, who: Cred, data: &[u8]) -> Result<usize, Errno> {
        self.f.write(who, data)
    }
    fn positional_write(&self, opened_for_write: bool) -> bool {
        self.f.positional_write(opened_for_write)
    }
}

impl FileSource for PidFile {
    /// io binds nothing: its open checks here (and its read again, `render_of`).
    fn may_open(&self, _who: Cred, _write: bool) -> Result<(), Errno> {
        let (_, p) = self.t.live()?;
        if matches!(self.what, What::Io) && !may_read_mm(&p) {
            return Err(EACCES);
        }
        Ok(())
    }
    /// `proc_mem_open(PTRACE_MODE_READ)` for the files that show the memory: the open's one check, on the image it
    /// binds (why: `/proc/<pid>/mem`'s bind, mem.rs).
    fn bind(&self, _who: Cred) -> Result<Option<Arc<dyn FileSource>>, Errno> {
        if !self.binds_mm() {
            return Ok(None);
        }
        let (_, p) = self.t.live()?;
        if !may_read_mm(&p) {
            return Err(EACCES);
        }
        Ok(Some(Arc::new(BoundFile { f: PidFile { t: self.t.clone(), what: self.what }, mm: Arc::downgrade(&p.mm) })))
    }
    fn render(&self, _who: Cred) -> Result<Vec<u8>, Errno> {
        let (g, p) = self.t.live()?;
        self.render_of(&g, &p)
    }
    fn write(&self, _who: Cred, data: &[u8]) -> Result<usize, Errno> {
        let (g, _) = self.t.live()?;
        match self.what {
            What::Comm => text::write_comm(&g, self.t.thread(&g).as_deref(), data),
            What::OomScoreAdj => text::write_oom_score_adj(&g, data, text::writer_has_sys_resource()),
            What::Tree => tree::write(&g, data),
            _ => Err(EIO),
        }
    }
    /// FS-16: everything but cmdline, environ, auxv and oom_score_adj is a seq_file in Linux (`proc_single_open`,
    /// `comm_open`, `seq_open` of maps/mounts: FMODE_PWRITE cleared, pwrite ESPIPE; linux-7.3.1/fs/proc/base.c).
    fn positional_write(&self, _opened_for_write: bool) -> bool {
        matches!(self.what, What::Cmdline | What::Environ | What::Auxv | What::OomScoreAdj)
    }
}

