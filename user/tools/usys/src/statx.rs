//! A file's status: struct stat (fstat, stat, lstat, newfstatat) and statx(2) for what struct stat lacks, a file's
//! birth time.

use crate::{SysResult, cpath, cpath_os, nr, raw, ret};

pub(crate) const AT_FDCWD: isize = -100;
pub(crate) const AT_SYMLINK_NOFOLLOW: usize = 0x100;
const STATX_BTIME: u32 = 0x800;

/// A file's birth time (stx_btime, seconds since the epoch), not following a last symlink; None when the file
/// system keeps none (the answer's stx_mask lacks STATX_BTIME, linux-7.3.1/fs/stat.c:707 cp_statx). Rust's std
/// reads it only on glibc; a static musl program gets "not available on this platform" there.
pub fn birth_time<P: AsRef<std::ffi::OsStr>>(path: P) -> SysResult<Option<i64>> {
    let p = cpath_os(path)?;
    let mut b = [0u8; 256];
    // SAFETY: the kernel reads p and writes one struct statx (256 bytes) into b.
    ret(unsafe { raw(nr::STATX, [AT_FDCWD as usize, p.as_ptr() as usize, AT_SYMLINK_NOFOLLOW, STATX_BTIME as usize, b.as_mut_ptr() as usize, 0]) })?;
    let mask = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let mut sec = [0u8; 8];
    sec.copy_from_slice(&b[80..88]);
    Ok((mask & STATX_BTIME != 0).then_some(i64::from_le_bytes(sec)))
}

/// The fields of `struct stat` (x86-64 layout, 144 bytes) the tests look at.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stat {
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u64,
    pub size: i64,
    pub blksize: i64,
    pub blocks: i64,
    pub mtime: (i64, i64),
}

pub(crate) fn u64_at(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}
pub(crate) fn u32_at(b: &[u8], o: usize) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[o..o + 4]);
    u32::from_le_bytes(a)
}

impl Stat {
    pub(crate) fn from(b: &[u8; 144]) -> Stat {
        Stat {
            dev: u64_at(b, 0),
            ino: u64_at(b, 8),
            nlink: u64_at(b, 16),
            mode: u32_at(b, 24),
            uid: u32_at(b, 28),
            gid: u32_at(b, 32),
            rdev: u64_at(b, 40),
            size: u64_at(b, 48) as i64,
            blksize: u64_at(b, 56) as i64,
            blocks: u64_at(b, 64) as i64,
            mtime: (u64_at(b, 88) as i64, u64_at(b, 96) as i64),
        }
    }
    pub fn file_type(&self) -> &'static str {
        match self.mode & 0o170000 {
            0o140000 => "socket",
            0o120000 => "symlink",
            0o100000 => "regular",
            0o060000 => "block",
            0o040000 => "directory",
            0o020000 => "char",
            0o010000 => "fifo",
            _ => "unknown",
        }
    }
}

pub fn fstat(fd: usize) -> SysResult<Stat> {
    let mut b = [0u8; 144];
    // SAFETY: the kernel writes one struct stat (144 bytes) into b.
    ret(unsafe { raw(nr::FSTAT, [fd, b.as_mut_ptr() as usize, 0, 0, 0, 0]) }).map(|_| Stat::from(&b))
}
pub fn stat(path: &str) -> SysResult<Stat> {
    let p = cpath(path)?;
    let mut b = [0u8; 144];
    // SAFETY: the kernel reads p and writes one struct stat into b.
    ret(unsafe { raw(nr::STAT, [p.as_ptr() as usize, b.as_mut_ptr() as usize, 0, 0, 0, 0]) }).map(|_| Stat::from(&b))
}
pub fn lstat(path: &str) -> SysResult<Stat> {
    let p = cpath(path)?;
    let mut b = [0u8; 144];
    // SAFETY: as stat.
    ret(unsafe { raw(nr::LSTAT, [p.as_ptr() as usize, b.as_mut_ptr() as usize, 0, 0, 0, 0]) }).map(|_| Stat::from(&b))
}
pub fn newfstatat<P: AsRef<std::ffi::OsStr>>(dirfd: isize, path: P, flags: usize) -> SysResult<Stat> {
    let p = cpath_os(path)?;
    let mut b = [0u8; 144];
    // SAFETY: as stat.
    ret(unsafe { raw(nr::NEWFSTATAT, [dirfd as usize, p.as_ptr() as usize, b.as_mut_ptr() as usize, flags, 0, 0]) })
        .map(|_| Stat::from(&b))
}
