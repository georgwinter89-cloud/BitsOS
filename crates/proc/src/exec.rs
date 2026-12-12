//! execve and execveat (linux-7.3.1/fs/exec.c `do_execveat_common` :1897, `alloc_bprm` :1510, `bprm_execve`
//! :1843, `do_open_execat` :769, `exec_binprm` :1794, `begin_new_exec` :1136 (comm :1281), `de_thread` :923;
//! fs/binfmt_script.c `load_script`). As `alloc_bprm`, the program file is opened (`exec_open`) before the
//! syscall layer counts and copies argv and envp, so an open error wins over their EFAULT and E2BIG.
//!
//! The new program is loaded completely into a fresh address space, and every other allocation that can fail is
//! made, *before* anything of the caller changes, so every error (ENOENT, EACCES, ENOEXEC, E2BIG, ENOMEM)
//! returns to the old program intact; Linux has a point of no return inside `load_elf_binary` and kills the
//! process for errors after it. The one step left after V2's point (an fd table to unshare that became shared
//! during de_thread) ends the process with SIGSEGV on failure, as Linux does. Then: the other
//! threads end (de_thread), a vfork parent is released, the fd table is unshared if another process uses it
//! and loses its close-on-exec fds, caught signals go back to SIG_DFL, and the group's table entry gets the new
//! image (same pid; a non-leader thread takes the leader's id).

use crate::task::{self, Thread};
use crate::{Process, SpawnError, elf, exit, image};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use hal::entry::UserContext;
use mm::AddressSpace;
use uapi::errno::*;
use vfs::abi::{AT_EMPTY_PATH, AT_FDCWD, AT_SYMLINK_NOFOLLOW};
use vfs::{Ctx, Errno, Path};

/// Interpreter levels (`#!`) before ELOOP (`exec_binprm`: depth 0..=5 run a handler).
const MAX_DEPTH: usize = 5;
/// `BINPRM_BUF_SIZE`: how much of a script's first line the kernel reads.
const BINPRM_BUF_SIZE: usize = 256;

klog::counter!(EXECS, "proc.execs");

/// Argument strings in one buffer (a hostile argv of many short strings costs its bytes, not a heap block
/// per string).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArgList {
    bytes: Vec<u8>,
    ends: Vec<u32>,
}

impl ArgList {
    pub fn new() -> Self {
        ArgList::default()
    }
    pub fn push(&mut self, s: &[u8]) -> Result<(), Errno> {
        self.bytes.try_reserve(s.len()).map_err(|_| ENOMEM)?;
        self.ends.try_reserve(1).map_err(|_| ENOMEM)?;
        self.bytes.extend_from_slice(s);
        self.ends.push(self.bytes.len() as u32);
        Ok(())
    }
    pub fn len(&self) -> usize {
        self.ends.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }
    pub fn get(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.bytes[start..self.ends[i] as usize]
    }
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.len()).map(|i| self.get(i))
    }
    /// The strings in the opposite order (the syscall layer copies them last first, as Linux).
    pub fn reversed(&self) -> Result<ArgList, Errno> {
        let mut r = ArgList::new();
        r.bytes.try_reserve(self.bytes.len()).map_err(|_| ENOMEM)?;
        for i in (0..self.len()).rev() {
            r.push(self.get(i))?;
        }
        Ok(r)
    }
}

/// What to run: the file (`dirfd` + `path` as execveat takes them) and the arguments, already copied from the
/// caller's memory with Linux's limits (the syscall layer does that; E2BIG and EFAULT are its answers).
pub struct ExecRequest {
    pub dirfd: i32,
    pub path: Vec<u8>,
    /// AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH | AT_EXECVE_CHECK (execveat; `exec_open` refused anything else).
    pub flags: u64,
    pub argv: ArgList,
    pub envp: ArgList,
}

/// Where the program file is, after the path walk.
pub enum ExecTarget {
    File(Path),
    /// An fd without a path (a pipe, a socket): not executable.
    NoPath,
}

/// The calling thread's view for path walks: its mount view, root, cwd and credentials.
fn view<'a>(p: &Process, ns: &'a Arc<vfs::MountNs>, t: &Thread) -> Ctx<'a> {
    let fs = t.fs(p);
    // SX-3a: the mount namespace's view (a state from the view it was copied from moves over first).
    if vfs::MountNs::copies_exist() {
        fs.enter(ns);
    }
    // SX-2: the process root (chroot) for absolute names; the cwd stays where it was.
    let root = fs.root().unwrap_or_else(|| ns.root_path());
    let cwd = fs.cwd().unwrap_or_else(|| ns.root_path());
    Ctx { ns, root, cwd, cred: p.fs_cred(), umask: fs.umask(), subject: p.subject() }
}

/// `bprm->filename`: what AT_EXECFN and the new `comm` are made of.
fn filename(dirfd: i32, path: &[u8]) -> Vec<u8> {
    if path.first() == Some(&b'/') || dirfd == AT_FDCWD {
        return path.to_vec();
    }
    if path.is_empty() {
        return format!("/dev/fd/{dirfd}").into_bytes();
    }
    let mut f = format!("/dev/fd/{dirfd}/").into_bytes();
    f.extend_from_slice(path);
    f
}

/// `do_open_execat`'s walk: the file `dirfd`/`path` names.
fn lookup(p: &Process, c: &Ctx<'_>, dirfd: i32, path: &[u8], flags: u64) -> Result<ExecTarget, Errno> {
    if path.is_empty() && flags & AT_EMPTY_PATH == 0 {
        return Err(ENOENT);
    }
    if path.is_empty() {
        // AT_EMPTY_PATH (the syscall layer refused an empty path without it): the fd itself, or the cwd.
        if dirfd == AT_FDCWD {
            return Ok(ExecTarget::File(c.cwd.clone()));
        }
        let f = p.fds.get(dirfd as u32 as usize)?;
        return Ok(f.path.clone().map_or(ExecTarget::NoPath, ExecTarget::File));
    }
    let base = if path[0] == b'/' || dirfd == AT_FDCWD {
        None
    } else {
        let f = p.fds.get(if dirfd < 0 { usize::MAX } else { dirfd as usize })?;
        match &f.path {
            Some(d) if d.dentry.is_dir() => Some(d.clone()),
            _ => return Err(ENOTDIR),
        }
    };
    let follow = flags & AT_SYMLINK_NOFOLLOW == 0;
    let found = c.lookup(base.as_ref(), path, follow)?;
    if !follow && found.dentry.inode.is_symlink() {
        return Err(ELOOP);
    }
    Ok(ExecTarget::File(found))
}

/// `may_open(MAY_EXEC)` and the regular-file check, B3; the file itself (AB-8: never read whole, its segments
/// map from the page cache).
fn open_exec(p: &Process, c: &Ctx<'_>, t: ExecTarget) -> Result<(Path, Arc<dyn vfs::File>, vfs::inode::DenyWrite), Errno> {
    let ExecTarget::File(path) = t else { return Err(EACCES) };
    let i = &path.dentry.inode;
    if !i.is_reg() {
        return Err(EACCES);
    }
    // FS-13 CR1: noexec before the permission bits, as Linux (linux-7.3.1/fs/namei.c:4262, fs/exec.c:790); this
    // covers the program, PT_INTERP and a script's interpreter alike.
    if path.noexec() {
        klog::event!(Info, "proc", "exec.noexec", pid = p.pid, mount = path.mnt.id);
        return Err(EACCES);
    }
    i.meta.permission(c.cred, vfs::inode::MAY_EXEC)?;
    // PM-1: no path text is built while the program has no path rule (allows_any is also true for KERNEL).
    if !policy::allows_any(&p.subject(), policy::AccessClass::Path) {
        let name = c.ns.path_of(&c.root, &path).unwrap_or_default();
        let text = String::from_utf8_lossy(&name);
        if let Err(d) = policy::check(&p.subject(), &policy::Access::Path { path: &text, write: false, create: false }) {
            klog::event!(Info, "proc", "exec.refused", pid = p.pid, path = &*text, reason = d.reason.as_str());
            return Err(EACCES);
        }
    }
    // `do_open_execat`: deny_write_access (ETXTBSY while the file is open for writing).
    let deny = i.deny_write()?;
    let f = vfs::node::file_of(&path.dentry);
    Ok((path, f, deny))
}

/// linux-7.3.1/fs/exec.c:1643 `bprm_fill_uid`: the ids a set-id program file gives. None where `mnt_may_suid`
/// says no (a nosuid mount, a mount of another mount namespace, a file system made in a user namespace the caller
/// is not in), under no_new_privs, when the exec permission is gone, or when the file's owner or group has no name
/// in the caller's user namespace (so a user namespace's root never runs a set-id file as its owner).
fn fill_uid(p: &Process, t: &Thread, c: &Ctx<'_>, file: &Path) -> crate::cred::FileIds {
    use crate::ns::user::MapKind;
    use vfs::abi::{S_ISGID, S_ISUID, S_IXGRP};
    let none = crate::cred::FileIds::default();
    let meta = &file.dentry.inode.meta;
    if !may_suid(p, file) || t.prctl().no_new_privs() || meta.mode() & (S_ISUID | S_ISGID) == 0 {
        return none;
    }
    // Mode, owner and the exec permission again under the inode's lock (BitsOS: the super block's names lock,
    // which `Ctx::setattr` holds): chown clears S_ISUID there while it sets the owner, so an exec beside it never
    // pairs the old mode with the new owner (CVE-2015-3339, Linux's "atomically reload" in bprm_fill_uid).
    let (mode, uid, gid, allowed) = {
        let _g = file.dentry.sb.lock_names();
        (meta.mode(), meta.uid(), meta.gid(), file.dentry.inode.permission(c.cred, vfs::inode::MAY_EXEC).is_ok())
    };
    if !allowed {
        return none;
    }
    let ns = &p.cred().user_ns;
    if ns.from_kernel(MapKind::Uid, uid).is_none() || ns.from_kernel(MapKind::Gid, gid).is_none() {
        return none;
    }
    crate::cred::FileIds {
        uid: (mode & S_ISUID != 0).then_some(uid),
        gid: (mode & (S_ISGID | S_IXGRP) == S_ISGID | S_IXGRP).then_some(gid),
    }
}

/// linux-7.3.1/fs/namespace.c:6669 `mnt_may_suid`: not nosuid, attached in the caller's mount namespace
/// (`check_mnt`: a mount reached through an fd or /proc/<pid>/root of another namespace counts as nosuid), and its
/// file system's user namespace is the caller's or above it (`current_in_userns(sb->s_user_ns)`).
fn may_suid(p: &Process, file: &Path) -> bool {
    if file.nosuid() || !p.mount_ns().check_mnt(&file.mnt) {
        return false;
    }
    match file.dentry.sb.owner() {
        None => true,
        // `fs_owner` sets only user namespaces; anything else is no namespace the caller is in.
        Some(o) => o.downcast::<crate::ns::user::UserNs>().is_ok_and(|ns| ns.is_ancestor_of(&p.cred().user_ns)),
    }
}

/// linux-7.3.1/fs/exec.c:1359 `would_dump`: a program file the caller may not read makes the new image
/// non-dumpable (`BINPRM_FLAGS_ENFORCE_NONDUMP`, then `suid_dumpable` 0 in `begin_new_exec` :1267), and the
/// exec user namespace climbs to the first one privileged over the file, so a namespace's owner cannot read
/// through /proc what the file hid from it.
fn would_dump(cred: &crate::cred::Cred, fs: vfs::Cred, path: &Path, user_ns: &mut Arc<crate::ns::user::UserNs>) -> bool {
    use crate::cred::{Cap, ns_capable};
    let i = &path.dentry.inode;
    // `inode_permission(MAY_READ)`: a synthetic file's own permission op, else `generic_permission`: the mode
    // bits (`acl_permission_check`, fs/namei.c:438), then the capability half (:549, :558): CAP_DAC_READ_SEARCH
    // or CAP_DAC_OVERRIDE in the caller's namespace when that namespace maps the file's owner and group. Not
    // vfs's `Meta::permission`: its fsuid-0 shortcut would let a root without those capabilities read.
    let own_op = match &i.data {
        vfs::inode::Data::Synth(f) => f.permission(fs, vfs::inode::MAY_READ).map(|r| r.is_ok()),
        _ => None,
    };
    let capable = |c: Cap| ns_capable(cred, &cred.user_ns, c) && privileged_over(&cred.user_ns, i);
    let readable = own_op.unwrap_or_else(|| mode_bits_allow(&i.meta, fs, vfs::inode::MAY_READ) || capable(Cap::DacReadSearch) || capable(Cap::DacOverride));
    if readable {
        return false;
    }
    while !user_ns.is_init() && !privileged_over(user_ns, i) {
        let Some(up) = user_ns.parent.clone() else { break };
        *user_ns = up;
    }
    true
}

/// linux-7.3.1/fs/namei.c:438 `acl_permission_check` (V2 has no ACLs): the owner's bits for the fs uid that owns
/// the file, else the group's for a member of its group, else the others'.
fn mode_bits_allow(m: &vfs::inode::Meta, fs: vfs::Cred, want: u32) -> bool {
    let mode = m.mode();
    let bits = if fs.uid == m.uid() {
        mode >> 6
    } else if vfs::inode::in_group(fs, m.gid()) {
        mode >> 3
    } else {
        mode
    };
    want & 7 & !bits == 0
}

/// linux-7.3.1/kernel/capability.c:472 `privileged_wrt_inode_uidgid`: `ns` maps the file's owner and group.
fn privileged_over(ns: &crate::ns::user::UserNs, i: &vfs::inode::Inode) -> bool {
    use crate::ns::user::MapKind;
    ns.from_kernel(MapKind::Uid, i.meta.uid()).is_some() && ns.from_kernel(MapKind::Gid, i.meta.gid()).is_some()
}

/// `prepare_binprm`: the first `BINPRM_BUF_SIZE` bytes (fewer for a short file).
fn head(f: &dyn vfs::File) -> Result<Vec<u8>, Errno> {
    let mut b = alloc::vec![0u8; BINPRM_BUF_SIZE];
    let mut got = 0;
    while got < b.len() {
        match f.read_at(got as u64, &mut b[got..])? {
            0 => break,
            n => got += n,
        }
    }
    b.truncate(got);
    Ok(b)
}

/// The errno for an interpreter whose headers `why` refuses: a short or failed read EIO (`elf_read` :430), not
/// an x86-64 ELF or bad program headers ELIBBAD (`load_elf_binary` :940-955), another type than ET_EXEC/ET_DYN
/// EINVAL (`load_elf_interp` :606; Linux finds that after the point of no return and the process dies with
/// SIGSEGV, V2 checks before it and execve returns EINVAL).
pub(crate) fn interp_errno(why: elf::ElfError) -> Errno {
    match why {
        elf::NOT_PROGRAM_TYPE => EINVAL,
        elf::SHORT_READ => uapi::errno::EIO,
        _ => uapi::ab::errno_more::ELIBBAD,
    }
}

/// `load_script`'s parse of a `#!` line over the first `BINPRM_BUF_SIZE` bytes, zero-padded like `bprm->buf`:
/// (interpreter, optional argument), or None when it is not a script. ENOEXEC for a line without an
/// interpreter or with a cut-off interpreter name. Everything after the name is one argument, as Linux does.
pub(crate) fn parse_shebang(head: &[u8]) -> Result<Option<(Vec<u8>, Option<Vec<u8>>)>, Errno> {
    let mut buf = [0u8; BINPRM_BUF_SIZE];
    let n = head.len().min(BINPRM_BUF_SIZE);
    buf[..n].copy_from_slice(&head[..n]);
    if buf[0] != b'#' || buf[1] != b'!' {
        return Ok(None);
    }
    let tab = |c: u8| c == b' ' || c == b'\t';
    let last = BINPRM_BUF_SIZE - 1;
    // `next_non_spacetab`/`next_terminator` look at [first, last] inclusive.
    let non_tab = |b: &[u8], from: usize, to: usize| (from..=to).find(|&i| !tab(b[i]));
    let term = |b: &[u8], from: usize, to: usize| (from..=to).find(|&i| tab(b[i]) || b[i] == 0);
    let mut i_end = match buf.iter().position(|&c| c == b'\n') {
        Some(i) => i,
        None => {
            let first = non_tab(&buf, 2, last).ok_or(ENOEXEC)?;
            // No later space, tab or NUL: the interpreter's name is cut off.
            term(&buf, first, last).ok_or(ENOEXEC)?;
            last
        }
    };
    while tab(buf[i_end - 1]) {
        i_end -= 1;
    }
    let i_name = match non_tab(&buf, 2, i_end) {
        Some(i) if i != i_end => i,
        _ => return Err(ENOEXEC),
    };
    let i_sep = term(&buf, i_name, i_end);
    let i_arg = match i_sep {
        Some(s) if buf[s] != 0 => non_tab(&buf, s, i_end),
        _ => None,
    };
    buf[i_end] = 0;
    if let (Some(s), Some(_)) = (i_sep, i_arg) {
        buf[s] = 0;
    }
    let cstr = |from: usize| -> Vec<u8> { buf[from..].iter().take_while(|&&c| c != 0).copied().collect() };
    Ok(Some((cstr(i_name), i_arg.map(cstr))))
}

/// The other threads end and are waited for (Linux `de_thread`). EAGAIN when another group action (an
/// exit_group, a kill, a second execve) is in progress: the caller is ending anyway.
fn de_thread(p: &Process, t: &Thread) -> Result<(), Errno> {
    let g = p.group();
    loop {
        if exit::alone(g) {
            return Ok(());
        }
        if g.group_exited() || g.dethreading() {
            return Err(EAGAIN);
        }
        g.begin_dethread(t.kthread());
        let others = exit::stop_siblings(g, t);
        for o in &others {
            while !o.wait_done(100_000_000) {
                if g.group_exited() {
                    g.end_dethread();
                    return Err(EAGAIN);
                }
                o.request_stop();
            }
        }
        g.end_dethread();
    }
}

/// A clean user FPU/SIMD state for the new program (Linux `fpu_flush_thread`).
fn clean_fpu() {
    let mut d = hal::xsave::read_user_regs();
    d.mxcsr = 0x1F80;
    d.fcw = 0x037F;
    d.regs.fill(0);
    d.kmask.fill(0);
    hal::xsave::load_user_regs(&d);
}

/// The flags `do_open_execat` takes (linux-7.3.1/fs/exec.c:780): anything else is EINVAL, before the name is
/// looked at.
pub fn exec_flags_valid(flags: u64) -> bool {
    flags & !(AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH | uapi::ab::exec::AT_EXECVE_CHECK) == 0
}

/// The program file `alloc_bprm` opened (`do_open_execat`): held, with its write denial, until `execve` runs it.
pub struct OpenedProgram {
    file: Path,
    f: Arc<dyn vfs::File>,
    deny: vfs::inode::DenyWrite,
}

/// `alloc_bprm`'s open of `dirfd`/`path` for thread `t` (the flags were checked by `exec_flags_valid`).
pub fn exec_open(p: &Process, t: &Thread, dirfd: i32, path: &[u8], flags: u64) -> Result<OpenedProgram, Errno> {
    let ns = p.mount_ns();
    let c = view(p, &ns, t);
    let (file, f, deny) = open_exec(p, &c, lookup(p, &c, dirfd, path, flags)?)?;
    Ok(OpenedProgram { file, f, deny })
}

/// execve/execveat for thread `t` of image `p` with the file `exec_open` opened. On success the thread
/// continues in the new program (its `ctx` is the new start); on an error nothing changed. AT_EXECVE_CHECK stops
/// after the open and the argument copy (`bprm_execve` :1864: `bprm->is_check`): 0, nothing read or changed.
pub fn execve(p: &Arc<Process>, t: &Arc<Thread>, ctx: &mut UserContext, r: &ExecRequest, opened: OpenedProgram) -> Result<(), Errno> {
    if !exec_flags_valid(r.flags) {
        return Err(EINVAL);
    }
    if r.flags & uapi::ab::exec::AT_EXECVE_CHECK != 0 {
        return Ok(());
    }
    let ns = p.mount_ns();
    let c = view(p, &ns, t);
    let fname = filename(r.dirfd, &r.path);
    let mut argv = r.argv.clone();
    let OpenedProgram { mut file, mut f, mut deny } = opened;
    // PM-3: the file execve named (a package's script too, not only its interpreter) decides the program id.
    let named = file.clone();
    // `BINPRM_FLAGS_PATH_INACCESSIBLE` (linux-7.3.1/fs/exec.c:1551): the name a script's interpreter would get,
    // /dev/fd/N/..., dies with the close-on-exec fd N, so a script there is ENOENT (fs/binfmt_script.c:93).
    let path_inaccessible = r.dirfd != AT_FDCWD && r.path.first() != Some(&b'/') && p.fds.cloexec(r.dirfd as u32 as usize).unwrap_or(false);
    // `bprm->interp`: the name the next interpreter gets as its script argument.
    let mut interp = fname.clone();
    let mut depth = 0;
    let elf = loop {
        match parse_shebang(&head(&*f)?)? {
            None => break image::Source::File { path: &file, file: &*f }.elf().map_err(|why| {
                klog::event!(Info, "proc", "exec.not_executable", pid = p.pid, path = String::from_utf8_lossy(&fname).as_ref(), why = why);
                ENOEXEC
            })?,
            Some((name, arg)) => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(ELOOP);
                }
                if path_inaccessible {
                    return Err(ENOENT);
                }
                if name.is_empty() {
                    return Err(ENOENT);
                }
                // argv[0] goes; the interpreter, its argument and the script's name come first.
                let mut a = ArgList::new();
                a.push(&name)?;
                if let Some(x) = arg {
                    a.push(&x)?;
                }
                a.push(&interp)?;
                for s in argv.iter().skip(1) {
                    a.push(s)?;
                }
                argv = a;
                interp = name.clone();
                (file, f, deny) = open_exec(p, &c, lookup(p, &c, AT_FDCWD, &name, 0)?)?;
            }
        }
    };
    // AB-8: PT_INTERP is opened like the program (`open_exec`: path walk from the root and cwd, MAY_EXEC,
    // regular file, B3); its headers are checked here, before anything changes.
    let interp = match &elf.interp {
        None => None,
        Some(name) => {
            // Its deny (`_ideny`) lasts until the load is done, as Linux's `allow_write_access(interpreter)`.
            let (ip, ifile, _ideny) = open_exec(p, &c, lookup(p, &c, AT_FDCWD, name, 0)?).inspect_err(|&e| {
                klog::event!(Info, "proc", "exec.interp_refused", pid = p.pid, interp = String::from_utf8_lossy(name).as_ref(), errno = e);
            })?;
            // The interpreter's own PT_INTERP is not followed (Linux loads one level).
            let ie = image::Source::File { path: &ip, file: &*ifile }.interp_elf().map_err(|why| {
                klog::event!(Info, "proc", "exec.interp_refused", pid = p.pid, interp = String::from_utf8_lossy(name).as_ref(), why = why);
                interp_errno(why)
            })?;
            Some((ip, ifile, ie, _ideny))
        }
    };
    let rlim_stack = p.limits.get(uapi::ab::rlimit::RLIMIT_STACK).map_or(uapi::ab::exec::STACK_RLIMIT, |l| l.cur);
    let stack = image::stack_size(rlim_stack);
    let mm = AddressSpace::with_fill(mm::Fill::OnFault).map_err(|_| ENOMEM)?;
    let mut a: Vec<&[u8]> = Vec::new();
    a.try_reserve(argv.len()).map_err(|_| ENOMEM)?;
    a.extend(argv.iter());
    let mut e: Vec<&[u8]> = Vec::new();
    e.try_reserve(r.envp.len()).map_err(|_| ENOMEM)?;
    e.extend(r.envp.iter());
    let prog = image::Image { src: image::Source::File { path: &file, file: &*f }, elf: &elf };
    let iimg = interp.as_ref().map(|(ip, ifile, ie, _)| image::Image { src: image::Source::File { path: ip, file: &**ifile }, elf: ie });
    // AB-13: the ids the new image gets (`cap_bprm_creds_from_file`); auxv shows them. STB: a set-id program
    // (the last file, so a script's own bits count for nothing) gives its owner, as `bprm_fill_uid`.
    // `check_unsafe_exec` is asked only when the file gives ids (its walk over all processes costs).
    let ids = fill_uid(p, t, &c, &file);
    // `bprm->per_clear`: the file gave ids (also when LSM_UNSAFE_SHARE takes them back below).
    let per_clear = ids != crate::cred::FileIds::default();
    let unsafe_share = per_clear && crate::fs_shared(&t.fs(p), p.pid);
    let crate::cred::ExecCred { cred, secure } = p.cred().for_exec(ids, unsafe_share);
    let cred = Arc::new(cred);
    // `begin_new_exec` (:1267) decides dumpable by the new effective and real ids, not by `secureexec`.
    let setid = cred.euid != cred.uid || cred.egid != cred.gid;
    // `begin_new_exec` (:1252): a secure exec lays out its memory with RLIMIT_STACK at most _STK_LIM, so the
    // caller's `ulimit -s unlimited` does not move a set-uid program's mmap area. The stack itself (`stack` above,
    // and the argument space) was sized before, as Linux sizes it before the clamp.
    let rlim_stack = if secure { rlim_stack.min(uapi::ab::exec::STACK_RLIMIT) } else { rlim_stack };
    // W53 AS: the layout is decided with the personality a set-id exec has already cleared (`begin_new_exec`
    // comes before binfmt_elf's PF_RANDOMIZE); the thread's own is cleared below, past the point of no return.
    let ex = crate::aslr::Exec::new(crate::aslr::exec_personality(t.prctl().personality(), per_clear), rlim_stack);
    let mut l = image::load(&mm, &prog, iimg.as_ref(), stack, &image::Strings { execfn: &fname, argv: &a, envp: &e }, &cred, secure, &ex).map_err(|e| match e {
        SpawnError::NotExecutable(why) => {
            klog::event!(Info, "proc", "exec.not_loadable", pid = p.pid, path = String::from_utf8_lossy(&fname).as_ref(), why = why);
            ENOEXEC
        }
        other => other.errno(),
    })?;
    drop((a, e));
    drop(iimg);
    drop(prog);
    // FS-13: the program and its interpreter for the start-up preload's record (while the view is at hand).
    let preload = (c.root.clone(), file.clone(), interp.as_ref().map(|(ip, ..)| ip.clone()));
    // `bprm_mm_init` (:269) stages the caller's user namespace; `would_dump` (:1213) checks the program that runs
    // (a script's last interpreter, as `bprm->file`) and binfmt_elf (fs/binfmt_elf.c:914) its PT_INTERP, with
    // the caller's own credentials (`commit_creds` comes later).
    let caller = p.cred();
    let mut exec_user_ns = caller.user_ns.clone();
    let mut nondump = would_dump(&caller, c.cred, &file, &mut exec_user_ns);
    if let Some((ip, ..)) = &interp {
        nondump |= would_dump(&caller, c.cred, ip, &mut exec_user_ns);
    }
    drop(caller);
    drop(interp);
    drop(f);
    let exe = String::from_utf8_lossy(&c.ns.path_of(&c.root, &file).unwrap_or_else(|| fname.clone())).into_owned();
    let exe_path = file.clone();
    let program = crate::program_id::at_exec(&exe, p.program, &named);
    drop(named);
    drop(c);
    // Everything that can fail is done before the caller changes: the argv copy for /proc and an own fd table
    // when another process shares this one (taken now; checked again after de_thread below).
    // `bprm->comm_from_dentry` (linux-7.3.1/fs/exec.c:1533, :1281): for fexecve (an fd and an empty name) the
    // name of the file that runs, not the "N" of /dev/fd/N; else `kbasename(bprm->filename)`.
    let name = if r.path.is_empty() && r.dirfd != AT_FDCWD {
        String::from_utf8_lossy(&file.dentry.name()).into_owned()
    } else {
        crate::base_name(&String::from_utf8_lossy(&fname))
    };
    let mut args: Vec<String> = Vec::new();
    args.try_reserve(argv.len()).map_err(|_| ENOMEM)?;
    args.extend(argv.iter().map(|s| String::from_utf8_lossy(s).into_owned()));
    let mut own_fds = if crate::fds_shared(&p.fds, p.pid) { Some(p.fds.duplicate()?) } else { None };

    // ---- the caller changes from here on (Linux `begin_new_exec`'s point of no return, fs/exec.c:1259) ------
    de_thread(p, t)?;
    let g = p.group();
    if !t.is_leader() {
        task::retid(t, g.tgid);
    }
    task::release_tid_words(t, p, crate::mm_shared(&p.mm, p.pid));
    if own_fds.is_none() && crate::fds_shared(&p.fds, p.pid) {
        // A sibling thread made a CLONE_FILES process between the look above and de_thread.
        match p.fds.duplicate() {
            Ok(d) => own_fds = Some(d),
            Err(e) => {
                // Past the point of no return Linux ends the process with SIGSEGV (`bprm_execve` :1877); the
                // old program cannot go on with its threads gone.
                klog::event!(Warn, "proc", "exec.failed_late", pid = p.pid, errno = e, what = "fd table");
                p.end_with(crate::ExitStatus::Signaled(uapi::ab::signal::SIGSEGV));
                return Err(e);
            }
        }
    }
    let fds = own_fds.map_or_else(|| p.fds.clone(), Arc::new);
    // AB-5: the POSIX record locks of the files close-on-exec closes go with them (`filp_close` →
    // `locks_remove_posix`).
    // PF-3 CR 2 (INT-W27): one pass under the table lock; what it closed is what loses its locks.
    let closing = fds.close_on_exec();
    crate::locks::closed_files(&fds, &closing);
    drop(closing);
    // `flush_signal_handlers` and `exit_itimers` (begin_new_exec): the POSIX timers go, the itimers stay.
    p.signals.with(|s| {
        s.reset_for_exec();
        s.drop_posix_timers();
    });
    t.reset_alt_stack();
    // `__set_task_comm` with that name.
    t.prctl().set_comm(crate::prctl_state::comm_of(name.as_bytes()));
    // `begin_new_exec`'s `commit_creds(bprm->cred)`. `cred` was taken before de_thread on purpose: in Linux
    // `bprm->cred` is the exec'ing task's own copy (`prepare_bprm_creds`), so a sibling's set*id while the
    // image loads changes only that sibling, which de_thread then ends. V2 keeps one set per group, so the
    // snapshot is what restores Linux's result (and keeps the auxv ids the same as the committed ones).
    g.set_cred(cred.clone());
    // `unshare_files` leaves `fs_struct` alone: the thread's state (its own, or the image's) goes on as the new
    // image's, which its only thread now shares.
    let fs = t.fs(p);
    // AB-10a: the new address space has no LDT (`destroy_context_ldt` with the old mm).
    let r = crate::Resources { mm: Arc::new(mm), ldt: hal::entry::segs::LdtSlot::new(), fds, fs, ns: p.ns.clone(), exec_user_ns };
    let new = crate::make_image(p.pid, crate::Exe { name, path: exe, argv: args, program, mcp: p.mcp }, &cred, r, g.clone());
    t.set_own_fs(None);
    // `unshare_files` gave the image a table of its own: this thread is its one user.
    if !Arc::ptr_eq(&new.fds, &p.fds) {
        t.count_on(&new.fds);
    }
    new.mm_flags.for_exec(&p.mm_flags);
    // MM-13: PR_SET_THP_DISABLE survives exec (Linux MMF_INIT_MASK); the new image's space gets it.
    new.mm.set_thp_disabled(new.mm_flags.thp_disabled());
    // `begin_new_exec` (:1267): dumpable again only when the program was readable and the effective ids are the
    // real ones (else `suid_dumpable`, 0).
    if per_clear {
        t.prctl().clear_personality_on_setid();
    }
    if secure {
        // "Make sure parent cannot signal privileged process" (`begin_new_exec` :1246).
        t.prctl().set_pdeath_signal(0);
    }
    if setid {
        new.mm_flags.set_dumpable(0);
    }
    if nondump {
        new.mm_flags.set_dumpable(0);
    }
    *new.saved_auxv.lock() = core::mem::take(&mut l.auxv);
    // MC-L CR 1 (INT-CL3T): the local tools door's program starts closed to the other programs of its user,
    // before its first instruction and before anyone can find the new image.
    crate::mcp_run::local::close_door_program(&new, Some(&exe_path));
    // AB-7a: /proc's view of the new image (`set_mm_exe_file`, the layout of `load_elf_binary`).
    *new.image_info.lock() = crate::procinfo::ImageInfo { exe: Some(exe_path), deny: Some(Arc::new(deny)), ..core::mem::take(&mut l.info) };
    let old = crate::replace_image(&new);
    g.set_image(&new);
    g.mark_exec();
    g.set_exit_signal(uapi::ab::signal::SIGCHLD);
    new.mm.activate();
    // A vfork parent sharing the old memory goes on now (Linux `exec_mm_release` → `complete_vfork_done`).
    g.vfork_done.complete();
    // AB-7c: the old image's peak stays the group's (`exec_mmap` → `setmax_mm_hiwater_rss`).
    g.note_maxrss(&p.mm);
    // The old image's memory goes now unless another process (that vfork parent) still runs on it.
    exit::release_memory(&p.mm, p.pid);
    // `set_mm_exe_file`: the old exe's deny-write goes with the old image (AB-8 CR2).
    let old_deny = p.image_info.lock().deny.take();
    drop(old_deny);
    drop(old);
    *ctx = UserContext::new(l.entry, l.rsp);
    // AB-10a (`flush_thread` + `start_thread`): no TLS slots, null DS/ES/FS/GS, the new image's (empty) LDT.
    hal::entry::segs::install(hal::entry::segs::Snapshot::default(), Some(new.ldt.clone()));
    clean_fpu();
    t.new_image.store(true, Ordering::Release);
    crate::perf_hook::image(&new, t.tid());
    EXECS.inc();
    vfs::preload::exec_started(new.pid, &new.ns, &preload.0, &preload.1, preload.2.as_ref());
    // DB2: a set-id file is noted (STB: it ran with the ids `fill_uid` gave).
    vfs::access::exec(new.pid, new.uid, &preload.1, preload.1.dentry.inode.meta.mode() & 0o6000 != 0);
    crate::tree::on_exec(&new);
    klog::event!(Info, "proc", "exec", pid = new.pid, path = new.path.as_str(), entry = klog::Hex(l.entry), pie = elf.is_pie, bias = klog::Hex(l.bias), interp_base = klog::Hex(l.interp_base), argc = argv.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sb(s: &[u8]) -> Result<Option<(Vec<u8>, Option<Vec<u8>>)>, Errno> {
        parse_shebang(s)
    }

    #[test]
    fn shebang_lines_like_linux() {
        assert_eq!(sb(b"\x7fELF"), Ok(None));
        assert_eq!(sb(b"#!/bin/sh\necho"), Ok(Some((b"/bin/sh".to_vec(), None))));
        assert_eq!(sb(b"#! /bin/sh -e \necho"), Ok(Some((b"/bin/sh".to_vec(), Some(b"-e".to_vec())))));
        // Everything after the interpreter is one argument (Linux does not split it).
        assert_eq!(sb(b"#!/usr/bin/env python3 -u\n"), Ok(Some((b"/usr/bin/env".to_vec(), Some(b"python3 -u".to_vec())))));
        assert_eq!(sb(b"#!\t/bin/x\t\t\n"), Ok(Some((b"/bin/x".to_vec(), None))));
        assert_eq!(sb(b"#!   \n"), Err(ENOEXEC), "no interpreter");
        // A short file without a newline: the zero padding ends the line (an empty name, then ENOENT).
        assert_eq!(sb(b"#!"), Ok(Some((b"".to_vec(), None))));
        // No newline in a short file: the interpreter ends at the end of the file.
        assert_eq!(sb(b"#!/bin/sh"), Ok(Some((b"/bin/sh".to_vec(), None))));
        // A 256-byte line without newline and without a space after the name: cut off, ENOEXEC.
        let mut long = b"#!/".to_vec();
        long.extend(vec![b'a'; 300]);
        assert_eq!(sb(&long), Err(ENOEXEC));
        // ... with a space after the name the name is complete, the argument may be cut.
        let mut ok = b"#!/bin/sh ".to_vec();
        ok.extend(vec![b'x'; 300]);
        let (n, a) = sb(&ok).unwrap().unwrap();
        assert_eq!(n, b"/bin/sh");
        assert_eq!(a.unwrap().len(), 255 - 10, "the last buffer byte becomes the NUL");
    }

    #[test]
    fn filenames_like_bprm() {
        assert_eq!(filename(AT_FDCWD, b"x/y"), b"x/y");
        assert_eq!(filename(5, b"/abs"), b"/abs");
        assert_eq!(filename(5, b""), b"/dev/fd/5");
        assert_eq!(filename(7, b"rel/p"), b"/dev/fd/7/rel/p");
    }
}
