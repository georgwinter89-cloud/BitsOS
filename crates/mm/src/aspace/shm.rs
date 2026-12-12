//! Shared anonymous memory (MM-5b, FS-5 change request 4): `mmap(MAP_SHARED|MAP_ANONYMOUS)` gets a nameless
//! tmpfs file, as Linux's `shmem_zero_setup` does, so every space that inherits the mapping through fork sees
//! the same pages, also pages first touched after the fork, and `madvise(DONTNEED)` drops only this space's
//! entries (the data stays in the object). The file's size is the mapping's length, charged to the commit by
//! its size at creation (`shmem_acct_size`), or page by page when the mapping is VM_NORESERVE (MAP_NORESERVE
//! outside overcommit mode 2), as Linux's `shmem_kernel_file_setup("dev/zero", size, vm_flags)`.
//!
//! The object lives on the kernel's own tmpfs (`vfs::memfd::shm_mount`, Linux `shm_mnt`), so no mount's size
//! bounds it; it lives as long as a mapping of it. It is made without the space's lock (the VFS takes its own
//! locks); the address checks run before and again after, so their errors come first, as on Linux.

use super::AsCore;
use crate::linux::Errno;
use crate::vma::{FileRef, VmaKind};
use alloc::sync::Arc;
use vfs::mmap::FileMap;

const PROT_READ: u64 = 1;
const PROT_WRITE: u64 = 2;
const MAP_SHARED: u64 = 0x01;

klog::counter!(SHM_OBJECTS, "mm.as.shm_objects");

/// A nameless, `len`-byte tmpfs file mapped shared (ENOMEM when the commit refuses it).
fn object(len: u64, noreserve: bool) -> Result<Arc<FileMap>, Errno> {
    let f = vfs::memfd::create_sysv(b"dev/zero", len, noreserve, vfs::Cred::ROOT).map_err(|_| Errno::NoMem)?;
    let m = vfs::mmap::check(&f, PROT_READ | PROT_WRITE, MAP_SHARED, 0, len).map_err(|_| Errno::NoMem)?;
    SHM_OBJECTS.inc();
    Ok(m.backing)
}

impl AsCore {
    pub(crate) fn mmap_shared_anon(&self, addr: u64, len: u64, prot: u64, flags: u64, off: u64, who: &crate::limits::Caller) -> Result<u64, Errno> {
        let plan = self.inner.lock().space.plan_mmap(addr, len, prot, flags, off)?;
        let obj = object(plan.len, plan.noreserve)?;
        let mut g = self.inner.lock();
        let plan = g.space.plan_mmap(addr, len, prot, flags, off)?;
        let file = FileRef::file(obj, 0, true, true);
        self.mmap_locked(&mut g, &plan, VmaKind::Anonymous, Some(file), who)
    }
}
