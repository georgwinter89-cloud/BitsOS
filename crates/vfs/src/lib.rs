//! Files (owner: FS; contracts `C: Pollable`, `B2 MountNs`, `B1 FsFreeze`, registries `devnode!`, `procfile!`).
//!
//! FS-1: the VFS core. Inodes (`inode`), dentries with the name cache and super blocks (`dentry`), mounts and
//! per-process mount views (`mount_ns`, B2), the path walk with Linux's rules (`walk`), name operations with
//! Linux's error order and the B3 policy hook (`ops`), open files and dynamic fd tables (`fd`), tmpfs as the
//! root (`tmpfs`), the initramfs unpacked into it at boot (`cpio`), and the file syscalls on an abstract
//! user memory (`sys`, registered by the `vfs-sys` glue crate). Freezing (B1) is per super block.
//! FS-2: devfs (`/dev` with null, zero, full, random, urandom, console, tty and every `devnode!`), the
//! synthetic file systems `/proc` and `/sys` (`synth`: `procfile!` texts and `procdir!` computed directories
//! whose content providers belong to their owners), the ChaCha20 generator (`random`) and the console hook for
//! IN (`tty`). FS-3: pipes and FIFOs (`pipe`), eventfd (`eventfd`), mknod's socket names and device numbers
//! (`special`). FS-4 epoll on `Pollable`, FS-5 the page cache, FS-10 memfd and file seals (`memfd`), FS-11 per-program views.
#![no_std]
#![forbid(unsafe_code)]
// `Arc::try_new`: page migration makes a page inside allocations, where a panic on an empty heap is no answer.
#![feature(allocator_ext)]

extern crate alloc;

pub mod abi;
pub mod access;
pub mod cpio;
pub mod dentry;
pub mod devfs;
pub mod epoll;
pub mod eventfd;
pub mod fd;
pub mod fpos;
pub mod frame;
pub mod fsops;
mod fsize;
pub mod hwmon;
pub mod index;
pub mod inotify;
pub mod inode;
mod kapi;
pub use kapi::read_secret;
pub mod memfd;
pub mod meta_shrink;
mod ktests;
mod pm_cost_ktest;
mod fs5_ktests;
mod mount_max_ktest;
pub mod mmap;
pub mod mount_ns;
pub mod mount_fs;
pub mod mount_ops;
pub mod names_before;
mod mount_binds;
mod mount_tree;
pub mod mountinfo;
pub mod node;
pub mod overlay;
pub mod ops;
mod cache_view;
pub mod pagecache;
pub mod pcpu;
pub mod pipe;
pub mod poll;
pub mod pollsys;
pub mod proc_instance;
pub mod pool;
pub mod preload;
pub mod random;
pub mod readahead;
pub mod reclaim;
pub mod setattr;
pub mod special;
pub mod statfs;
pub mod synth;
pub mod sys;
mod sys_page;
pub mod sys_attr;
pub mod sys_copy;
pub mod sys_xattr;
pub mod sys_mount;
pub mod sysctl;
pub mod tmpfs;
pub mod trash;
pub mod tty;
mod user_mem;
pub mod walk;
pub mod writeback;

#[cfg(test)]
mod cases_test;
#[cfg(test)]
mod fs1b_tests;
#[cfg(test)]
mod fixer_tests;
#[cfg(test)]
mod fsize_tests;
#[cfg(test)]
mod more_tests;
#[cfg(test)]
mod mnt_tests;
#[cfg(test)]
mod fs2_tests;
#[cfg(test)]
mod fs5_tests;
#[cfg(test)]
mod cut_tests;
#[cfg(test)]
mod fs12_tests;
#[cfg(test)]
mod fs14b_tests;
#[cfg(test)]
mod fs8c_tests;
#[cfg(test)]
mod freeze_stop_tests;
#[cfg(test)]
mod fs3_tests;
#[cfg(test)]
mod fs4_tests;
#[cfg(test)]
mod fs17_tests;
#[cfg(test)]
mod fs10_tests;
#[cfg(test)]
mod pf3_tests;
#[cfg(test)]
mod pf4_tests;
#[cfg(test)]
mod pf5_tests;
#[cfg(test)]
mod fs13_tests;
#[cfg(test)]
mod fs13_preload_tests;
#[cfg(test)]
mod mm9_reclaim_tests;
#[cfg(test)]
mod bl0_tests;
#[cfg(test)]
mod fsw2_tests;
#[cfg(test)]
mod fpos_tests;
#[cfg(test)]
mod l7r_tests;

pub use dentry::{Dentry, SuperBlock};
pub use fsops::FsOps;
pub use fd::{FdTable, FsState, OpenFile, OpenFlags};
pub use inode::{Cred, Inode};
pub use mount_ns::{MNT_LOCKED, MNT_NOATIME, MNT_NODEV, MNT_NODIRATIME, MNT_NOEXEC, MNT_NOSUID, MNT_NOSYMFOLLOW, MNT_READONLY, MNT_RELATIME, MNT_UNBINDABLE, Mount, Path};
pub use node::{File, MountNs, NodeFile};
pub use ops::{Ctx, OwnFolders, set_own_folders};
pub use poll::{Events, Pollable};

/// The G0 name of a tree node: a dentry.
pub type Node = Dentry;

use alloc::sync::Arc;

/// Errors are Linux errno values (positive); syscalls return them negated.
pub type Errno = i64;

/// A device node registered by its owner crate: `vfs::devnode!("/dev/null", make_null);`
pub struct DevNodeEntry {
    pub path: &'static str,
    pub make: fn() -> Arc<dyn File>,
}
kreg::declare!(pub DEVNODES: DevNodeEntry = "devnode");

/// A synthetic /proc or /sys file: `vfs::procfile!("/proc/meminfo", render_meminfo);` (text made per open; the
/// path may be anywhere, `/proc/...` and `/sys/...` land on those file systems). The mode is 0444 unless the
/// owner names one: `vfs::procfile!("/proc/pagetypeinfo", render, 0o400);` (Linux's root-only files).
pub struct ProcFileEntry {
    pub path: &'static str,
    pub render: fn() -> alloc::string::String,
    pub mode: u32,
}
kreg::declare!(pub PROCFILES: ProcFileEntry = "procfile");

/// A computed directory of `/proc` or `/sys`, attached at `path` (made when missing):
/// `vfs::procdir!("/proc", pid_dirs);` with `fn pid_dirs() -> Arc<dyn vfs::synth::DirSource>`. Several sources
/// on one directory are merged (see `synth`).
pub struct ProcDirEntry {
    pub path: &'static str,
    pub make: fn() -> Arc<dyn synth::DirSource>,
}
kreg::declare!(pub PROCDIRS: ProcDirEntry = "procdir");

#[doc(hidden)]
pub use kreg as __kreg;
#[doc(hidden)]
pub use klog as __klog;

#[macro_export]
macro_rules! devnode {
    ($path:literal, $make:path) => {
        $crate::__kreg::register!("devnode", $crate::DevNodeEntry, $crate::DevNodeEntry { path: $path, make: $make });
    };
}
#[macro_export]
macro_rules! procdir {
    ($path:literal, $make:path) => {
        $crate::__kreg::register!("procdir", $crate::ProcDirEntry, $crate::ProcDirEntry { path: $path, make: $make });
    };
}
#[macro_export]
macro_rules! procfile {
    ($path:literal, $render:path) => {
        $crate::procfile!($path, $render, 0o444);
    };
    ($path:literal, $render:path, $mode:expr) => {
        $crate::__kreg::register!("procfile", $crate::ProcFileEntry, $crate::ProcFileEntry { path: $path, render: $render, mode: $mode });
    };
}

/// B1: a file system that can be frozen for a consistent snapshot (all dirty data written, new writes held
/// back until `thaw`). Every file system implements it; tmpfs (`SuperBlock`) trivially.
pub trait FsFreeze: Send + Sync {
    fn freeze(&self) -> Result<(), Errno>;
    fn thaw(&self);
}

static ROOT_NS: ksync::Once<Arc<MountNs>> = ksync::Once::new();

/// The boot mount view: tmpfs at `/`. Processes hold an `Arc<MountNs>` (B2) and inherit it; FS-11 gives
/// programs their own views (`MountNs::copy_for`).
pub fn root_ns() -> Arc<MountNs> {
    ROOT_NS.get_or_init(|| Arc::new(MountNs::new_empty())).clone()
}

/// Kernel init: unpack the initramfs into the root view (everything is copied: the caller may release the
/// module afterwards), make `/tmp` (1777), mount devtmpfs, proc and sysfs and make the registered nodes.
pub fn init(initramfs: Option<&[u8]>) -> Result<usize, &'static str> {
    let ns = root_ns();
    let mut st = cpio::Unpacked::default();
    let mut result = Ok(());
    if let Some(data) = initramfs {
        match cpio::unpack(data, &ns) {
            Ok(s) => st = s,
            Err(e) => {
                klog::event!(Error, "vfs", "initramfs.bad", error = alloc::format!("{e:?}"), bytes = data.len(); "entries before the error were kept");
                result = Err("initramfs: bad cpio archive");
            }
        }
    }
    // FS-5: /tmp is a tmpfs of its own (1777, bounded by the pool); without it a directory of the root.
    // AB-7c: nosuid,nodev as systemd's tmp.mount (strictatime there: no relatime).
    if let Err(e) = tmpfs::mount_new(&ns, "/tmp", 0o1777, None).map(|m| m.set_flags(MNT_NOSUID | MNT_NODEV)) {
        klog::event!(Warn, "vfs", "tmp.failed", errno = e; "/tmp stays a directory of the root file system");
        if let Ok(d) = ns.mkdir_p("/tmp") {
            d.inode.meta.set_perm(0o1777);
        }
    }
    let made = devfs::populate(&ns);
    // /dev/shm (POSIX shared memory, Chromium's shm files): a tmpfs on the devtmpfs, 1777 as on Linux.
    if let Err(e) = tmpfs::mount_new(&ns, "/dev/shm", 0o1777, None).map(|m| m.set_flags(MNT_NOSUID | MNT_NODEV)) {
        klog::event!(Warn, "vfs", "shm.failed", errno = e; "no /dev/shm: shm_open fails in programs");
    }
    // What udev and systemd leave in every Linux's /dev: bash's `<(cmd)` opens /dev/fd/63.
    for (link, target) in [("/dev/fd", "/proc/self/fd"), ("/dev/stdin", "/proc/self/fd/0"), ("/dev/stdout", "/proc/self/fd/1"), ("/dev/stderr", "/proc/self/fd/2")] {
        if let Err(e) = ns.create_symlink(link, target) {
            klog::event!(Warn, "vfs", "dev_link.failed", errno = e; "a link of /dev is missing");
        }
    }
    klog::event!(
        Info,
        "vfs",
        "root.ready",
        fs = "tmpfs",
        initramfs_bytes = initramfs.map(|d| d.len()).unwrap_or(0),
        files = st.files,
        dirs = st.dirs,
        symlinks = st.symlinks,
        hardlinks = st.hardlinks,
        nodes = st.nodes,
        skipped = st.skipped,
        data_bytes = st.bytes,
        devnodes = made.devnodes,
        procfiles = made.procfiles,
        procdirs = made.procdirs,
        node_failures = made.failed
    );
    result.map(|_| st.files)
}
