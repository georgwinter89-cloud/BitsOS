//! RV-8: RLIMIT_FSIZE as Linux 7.3.1 bounds a regular file of a file system (page-cache files: tmpfs, memfd,
//! FAT, ext4); pipes, sockets, devices and /proc files are not bounded. A write at or past the limit sends the
//! caller SIGXFSZ and answers EFBIG, one that crosses it is cut short at the limit (`generic_write_check_limits`,
//! fs/read_write.c:1710; O_APPEND writes are checked at the end, :1748); growing a file past it by truncate or
//! fallocate does the same (`inode_newsize_ok`, fs/attr.c:250). The limit and the signal are the caller's
//! (`UserMem`: the calling process); the kernel's own calls have none.

use crate::fd::OpenFile;
use crate::inode::{Data, Inode, MAY_WRITE};
use crate::mount_ns::Path;
use crate::ops::Ctx;
use crate::sys::UserMem;
use crate::Errno;
use uapi::ab::rlimit::RLIM_INFINITY;
use uapi::errno::*;

/// How much of a write of `count` bytes at `pos` (None, RWF_APPEND, or O_APPEND: at the end) the caller's limit
/// lets through (`generic_write_checks_count`: nothing to write is never refused).
pub(crate) fn clip(caller: &dyn UserMem, f: &OpenFile, pos: Option<u64>, count: u64) -> Result<u64, Errno> {
    if count == 0 || f.data_inode().is_none() {
        return Ok(count);
    }
    let pos = match pos {
        Some(p) if !f.appending() => p,
        _ => f.file.size(),
    };
    clip_at(caller, pos, count)
}

/// A write of `count` bytes at `pos` (O_APPEND: at the end) as far as the caller's limit and then the file's seals
/// let it through.
pub(crate) fn write_clip(caller: &dyn UserMem, f: &OpenFile, pos: u64, count: u64) -> Result<u64, Errno> {
    f.seal_clip(pos, clip(caller, f, Some(pos), count)?)
}

/// `generic_write_check_limits` at `pos` (copy_file_range asks it also for 0 bytes).
pub(crate) fn clip_at(caller: &dyn UserMem, pos: u64, count: u64) -> Result<u64, Errno> {
    let limit = caller.fsize_limit();
    if limit == RLIM_INFINITY {
        return Ok(count);
    }
    if pos >= limit {
        caller.fsize_exceeded();
        return Err(EFBIG);
    }
    Ok(count.min(limit - pos))
}

/// `inode_newsize_ok`: `i` may grow to `size` (a shrink always may).
pub(crate) fn grow_ok(caller: Option<&dyn UserMem>, i: &Inode, size: u64) -> Result<(), Errno> {
    let Some(caller) = caller else { return Ok(()) };
    let limit = caller.fsize_limit();
    if size > i.size() && limit != RLIM_INFINITY && size > limit {
        caller.fsize_exceeded();
        return Err(EFBIG);
    }
    Ok(())
}

/// fallocate's growth check per file system, after the file system's own mode refusal (EOPNOTSUPP, no signal):
/// tmpfs asks for every mode but a hole punch (`shmem_fallocate`, mm/shmem.c:3682), the others only without
/// FALLOC_FL_KEEP_SIZE (ext4_zero_range :4801, fat_cont_expand).
pub(crate) fn fallocate_ok(caller: &dyn UserMem, i: &Inode, mode: u32, end: u64) -> Result<(), Errno> {
    if !i.fallocate_takes(mode) {
        return Ok(());
    }
    let punch = mode & crate::abi::FALLOC_FL_PUNCH_HOLE != 0;
    let keep = mode & crate::abi::FALLOC_FL_KEEP_SIZE != 0;
    let asks = match &i.data {
        Data::Reg(_) => !punch,
        _ => !keep,
    };
    if asks { grow_ok(Some(caller), i, end) } else { Ok(()) }
}

impl Ctx<'_> {
    /// truncate(path, len) (`len` already checked >= 0) for the kernel's own callers: no file size limit.
    pub fn truncate(&self, base: Option<&Path>, path: &[u8], len: u64) -> Result<(), Errno> {
        self.truncate_for(base, path, len, None)
    }

    /// truncate(2): `truncate` with the calling program's RLIMIT_FSIZE (`caller`).
    pub fn truncate_for(&self, base: Option<&Path>, path: &[u8], len: u64, caller: Option<&dyn UserMem>) -> Result<(), Errno> {
        let p = self.lookup(base, path, true)?;
        let i = &p.dentry.inode;
        if i.is_dir() {
            return Err(EISDIR);
        }
        if !i.is_reg() {
            return Err(EINVAL);
        }
        if p.mnt.is_readonly() {
            return Err(EROFS);
        }
        if let Some(o) = &p.dentry.sb.ops {
            o.may_write(&p.dentry)?;
        }
        i.permission(self.cred, MAY_WRITE)?;
        // `vfs_truncate`: get_write_access (ETXTBSY for a running program's file).
        let _w = i.get_write_access()?;
        self.policy(&p, None, true, false)?;
        let _g = p.dentry.sb.write_begin()?;
        grow_ok(caller, i, len)?;
        i.truncate(len)?;
        crate::inotify::hooks::changed(&p.dentry, crate::setattr::ATTR_MTIME, true);
        Ok(())
    }
}
