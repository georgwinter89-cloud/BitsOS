//! tmpfs: the root file system and, since FS-5, the instances at `/tmp` and `/dev/shm`. Names live in the
//! dentry tree (`dentry.rs`), content in the page cache of each file (`pagecache.rs`); everything is RAM.
//! Every instance has its own pool (`SuperBlock::pool`): files are charged when their pages are allocated,
//! against the system's commit (ENOMEM) and the instance's own size (ENOSPC, Linux's `size=`): half of RAM by
//! default, as Linux's `shmem_default_max_blocks` (linux-7.3.1/mm/shmem.c:147), for every mount, `/tmp` and
//! `/dev/shm` among them. Only the kernel's own instance behind memfds and shared memory (`memfd::shm_mount`,
//! Linux's `shm_mnt`, a kernel mount) has none.

use crate::dentry::{Dentry, SuperBlock};
use crate::inode::{Cred, Data, Inode};
use crate::mount_ns::{Mount, MountNs};
use crate::Errno;
use alloc::sync::Arc;
use uapi::errno::*;

/// A new tmpfs instance: its super block and root directory (`mode` incl. permission bits, owner root).
pub fn new_fs(perm: u32) -> (Arc<SuperBlock>, Arc<Dentry>) {
    new_fs_as("tmpfs", perm)
}

/// Linux `shmem_default_max_blocks`: half of RAM in pages (None without a frame allocator: host tests).
pub fn default_size() -> Option<u64> {
    crate::pool::ram_pages().map(|p| p / 2)
}

/// Linux `shmem_default_max_inodes`: RAM pages / 2 on x86-64 (no highmem; None without a frame allocator).
pub fn default_inodes() -> Option<u64> {
    crate::pool::ram_pages().map(|p| p / 2)
}

/// A tmpfs instance under another type name (FS-2: "devtmpfs" for `/dev`), with the default size and inodes.
pub fn new_fs_as(fstype: &'static str, perm: u32) -> (Arc<SuperBlock>, Arc<Dentry>) {
    let sb = SuperBlock::new(fstype);
    sb.pool.set_size(default_size());
    sb.pool.set_max_inodes(default_inodes());
    sb.set_options(&options(perm, None));
    let root = Inode::new(sb.next_ino(), uapi::S_IFDIR | (perm & 0o7777), Cred::ROOT, Data::Dir);
    let d = Dentry::new_root(sb.clone(), root);
    (sb, d)
}

/// A mount of a new tmpfs (root 0755 like the initramfs root).
pub fn new_mount() -> Arc<Mount> {
    let (sb, root) = new_fs(0o755);
    Mount::new(sb, root, false)
}

/// Mounts a new tmpfs on `path` of `ns` (made when missing) with root permissions `perm` and its size in pages
/// (None: the default, half of RAM). EBUSY when a tmpfs root is mounted right there already.
pub fn mount_new(ns: &MountNs, path: &str, perm: u32, size_pages: Option<u64>) -> Result<Arc<Mount>, Errno> {
    ns.mkdir_p(path)?;
    let at = ns.lookup_path(path.as_bytes(), true)?;
    if at.is_mount_root() && at.mnt.sb.fstype == "tmpfs" && !Arc::ptr_eq(&at.mnt, &ns.root_path().mnt) {
        return Err(EBUSY);
    }
    let (sb, root) = new_fs(perm);
    if size_pages.is_some() {
        sb.pool.set_size(size_pages);
    }
    sb.set_options(&options(perm, size_pages));
    ns.mount(&at, sb, root, false)
}

/// Whether `shmem_show_options` prints a size of `pages` (shmem.c:4860: only one other than the default).
pub fn shows_size(pages: u64) -> bool {
    Some(pages) != default_size()
}

/// AB-7c: what Linux's `shmem_show_options` (linux-7.3.1/mm/shmem.c:4855) prints for these mount options: the size
/// when one other than the default was given, the root mode unless 1777, and `inode64` (V2's inode numbers are
/// 64-bit). `nr_inodes` is always Linux's default (FS-15, statfs), which `shmem_show_options` leaves out; no
/// uid/gid or huge pages.
pub fn options(perm: u32, size_pages: Option<u64>) -> alloc::string::String {
    use core::fmt::Write;
    let mut s = alloc::string::String::new();
    if let Some(p) = size_pages.filter(|&p| shows_size(p)) {
        let _ = write!(s, ",size={}k", p * 4);
    }
    if perm & 0o7777 != 0o1777 {
        let _ = write!(s, ",mode={:03o}", perm & 0o7777);
    }
    s.push_str(",inode64");
    s
}
