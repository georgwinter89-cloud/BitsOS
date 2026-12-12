//! Files and folders opened below a folder held open, one name at a time and never through a link: the walk
//! Linux's openat2(2) does with RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS (linux-7.3.1/include/uapi/linux/openat2.h:
//! 22-37). V2's kernel has no openat2, so every name is its own openat(2) with O_NOFOLLOW, which is the same walk.
//! Root uses it where another user owns the folder (the package hooks' output folder, audit B1): a link that user
//! puts anywhere on the way is refused, and nothing outside the held folder is reached. The open flags live here
//! once for every program (x86_64 takes the generic values, linux-7.3.1/include/uapi/asm-generic/fcntl.h).

use crate::statx::{AT_FDCWD, AT_SYMLINK_NOFOLLOW, newfstatat};
use crate::{ENOENT, Errno, Stat, SysResult, cpath_os, nr, raw, ret};
use std::ffi::{OsStr, OsString};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

pub const O_RDONLY: usize = 0;
pub const O_NOCTTY: usize = 0o400;
pub const O_NONBLOCK: usize = 0o4000;
pub const O_DIRECTORY: usize = 0o200000;
pub const O_NOFOLLOW: usize = 0o400000;
pub const O_CLOEXEC: usize = 0o2000000;
/// A file root reads from a folder another user can write: never through a last link, never blocking on a FIFO
/// (fs/fifo.c:fifo_open waits for a writer without O_NONBLOCK; a regular file ignores it), never taking a tty as
/// the controlling terminal. The type itself is checked on the open file (fstat), after the open.
pub const O_PLAIN: usize = O_NOFOLLOW | O_NONBLOCK | O_NOCTTY;
const EXDEV: Errno = Errno(18);
const ENOTDIR: Errno = Errno(20);
const ELOOP: Errno = Errno(40);

/// One name of the held folder, for `at` and `look`: empty is ENOENT and `..` EXDEV (it leaves the held folder),
/// as openat2 answers them; `.` is the folder itself. A `/` inside is EINVAL: these two calls take one name by
/// their own rule (a path goes through `walk`).
fn one_name(name: &OsStr) -> SysResult<()> {
    match name.as_bytes() {
        b"" => Err(ENOENT),
        b".." => Err(EXDEV),
        n if n.contains(&b'/') => Err(crate::EINVAL),
        _ => Ok(()),
    }
}

fn openat_raw(dir: isize, name: &OsStr, flags: usize) -> SysResult<OwnedFd> {
    let p = cpath_os(name)?;
    // SAFETY: p is a NUL-terminated string the kernel only reads.
    let fd = ret(unsafe { raw(nr::OPENAT, [dir as usize, p.as_ptr() as usize, flags | O_CLOEXEC, 0, 0, 0]) })?;
    // SAFETY: the kernel just returned this descriptor to us; nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// The folder `path`, never through a last link (it is opened, not looked at first).
pub fn dir<P: AsRef<OsStr>>(path: P) -> SysResult<OwnedFd> {
    openat_raw(AT_FDCWD, path.as_ref(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW)
}

/// The entry `name` of `dir` itself (one name), opened with `flags` and never through a link. A link there is
/// openat2's answer: ELOOP, unless `flags` hold O_NOFOLLOW themselves (then the kernel's own, ENOTDIR where a
/// folder was asked for); openat with O_DIRECTORY | O_NOFOLLOW alone answers ENOTDIR.
pub fn at(dir: BorrowedFd, name: &OsStr, flags: usize) -> SysResult<OwnedFd> {
    one_name(name)?;
    openat_raw(dir.as_raw_fd() as isize, name, flags | O_NOFOLLOW).map_err(|e| match e {
        ENOTDIR if flags & O_NOFOLLOW == 0 && look(dir, name).is_ok_and(|st| st.file_type() == "symlink") => ELOOP,
        e => e,
    })
}

fn cur<'a>(held: &'a [OwnedFd], dir: BorrowedFd<'a>) -> BorrowedFd<'a> {
    held.last().map_or(dir, AsFd::as_fd)
}

/// `rel` (`a/b/c`) below `dir`, answered as openat2(2) with RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS answers it
/// (beneath_tests compares both on the host's kernel): every folder on the way opened as a folder without
/// following a link, the last name with `flags`, also never through a link (`at`'s answers). A link on the way is
/// ELOOP; a `..` that leaves `dir` or an absolute path EXDEV; an empty path ENOENT; a trailing `/` asks for a folder.
pub fn walk(dir: BorrowedFd, rel: &str, flags: usize) -> SysResult<OwnedFd> {
    if rel.is_empty() {
        return Err(ENOENT);
    }
    if rel.starts_with('/') {
        return Err(EXDEV);
    }
    let flags = if rel.ends_with('/') { flags | O_DIRECTORY } else { flags };
    let names: Vec<&str> = rel.split('/').filter(|n| !n.is_empty() && *n != ".").collect();
    // The folders walked into below `dir`; a `..` goes back one and never above `dir`.
    let mut held: Vec<OwnedFd> = Vec::new();
    let Some((last, way)) = names.split_last() else { return openat_raw(dir.as_raw_fd() as isize, OsStr::new("."), flags) };
    for n in way {
        if *n == ".." {
            held.pop().ok_or(EXDEV)?;
        } else {
            let next = at(cur(&held, dir), OsStr::new(n), O_RDONLY | O_DIRECTORY)?;
            held.push(next);
        }
    }
    if *last == ".." {
        held.pop().ok_or(EXDEV)?;
        return openat_raw(cur(&held, dir).as_raw_fd() as isize, OsStr::new("."), flags);
    }
    at(cur(&held, dir), OsStr::new(last), flags)
}

/// The entry `name` of `dir` as it is (a link is the link: fstatat with AT_SYMLINK_NOFOLLOW).
pub fn look(dir: BorrowedFd, name: &OsStr) -> SysResult<Stat> {
    one_name(name)?;
    newfstatat(dir.as_raw_fd() as isize, name, AT_SYMLINK_NOFOLLOW)
}

/// The names in `dir` (without `.` and `..`). Listed through a fresh open of the folder, so the held descriptor's
/// own position never moves and the list can be taken again.
pub fn names(dir: BorrowedFd) -> SysResult<Vec<OsString>> {
    let fresh = openat_raw(dir.as_raw_fd() as isize, OsStr::new("."), O_RDONLY | O_DIRECTORY)?;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 32 << 10];
    loop {
        let n = crate::getdents64(fresh.as_raw_fd() as usize, &mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        for (name, _) in crate::parse_dirents(&buf[..n]) {
            if name != b"." && name != b".." {
                out.push(OsString::from_vec(name));
            }
        }
    }
}

#[cfg(test)]
#[path = "beneath_tests.rs"]
mod tests;
