//! The super block's names lock (`vfs.sb.ns`) and, W67 (the Steam jam, Mini-PC 03.12.2026: up to 14 s on it), the
//! work a rename asks of the file system before it. Every create, rename, remove and setattr of one file system
//! takes that one lock; whatever the file system waits for under it every other name change of that file system
//! waits for too. A regular file renamed over another name has its data written first (ext4's auto_da_alloc): that
//! write is asked for before the lock (`FsOps::before_replace`), with no VFS lock held. The names may change between
//! the two; the work done there only makes the change under the lock short, it never decides what the change does.

use crate::Errno;
use crate::abi;
use crate::dentry::SuperBlock;
use crate::inode::Inode;
use crate::mount_ns::Path;
use crate::ops::Ctx;
use alloc::sync::Arc;
use ksync::MutexGuard;

impl SuperBlock {
    /// Held while names on this file system change. Its waiters name the holder's call site (`#[track_caller]`).
    #[track_caller]
    pub fn lock_names(&self) -> MutexGuard<'_, ()> {
        self.ns_lock.lock()
    }

    /// `lock_names` for a rename that puts the regular file `replacing` over another name (`Ctx::replaced_file`):
    /// the file system's `before_replace` first. Its error is the rename's answer.
    #[track_caller]
    pub fn lock_names_for_rename(&self, replacing: Option<Arc<Inode>>) -> Result<MutexGuard<'_, ()>, Errno> {
        if let (Some(o), Some(old)) = (&self.ops, replacing) {
            o.before_replace(&old)?;
        }
        Ok(self.lock_names())
    }
}

impl Ctx<'_> {
    /// The regular file a rename with `flags` of `oname` in `odir` to `nname` in `ndir` puts over an existing
    /// file, as the names are now (no lock held). None where the rename under the lock replaces no file or fails
    /// anyway, so no caller makes another file's data be written for a rename it may not do: RENAME_NOREPLACE
    /// (EEXIST), RENAME_EXCHANGE (no file goes away), the same inode under both names (nothing to do), a directory
    /// as the target (EISDIR), and a caller that `may_delete` refuses for either name. Linux reaches auto_da_alloc
    /// only in `ext4_rename`, after `vfs_rename`'s checks (linux-7.3.1/fs/ext4/namei.c:3877). The checks here only
    /// spare that write: the same ones under the lock give the rename's answer.
    pub(crate) fn replaced_file(&self, odir: &Path, oname: &[u8], ndir: &Path, nname: &[u8], flags: u64) -> Option<Arc<Inode>> {
        if flags & (abi::RENAME_NOREPLACE | abi::RENAME_EXCHANGE) != 0 {
            return None;
        }
        let (old, new) = (odir.dentry.child(oname)?, ndir.dentry.child(nname)?);
        let replaces = old.inode.is_reg() && !new.is_dir() && !Arc::ptr_eq(&old.inode, &new.inode);
        let allowed = || self.may_delete(odir, &old, false).is_ok() && self.may_delete(ndir, &new, false).is_ok();
        (replaces && allowed()).then(|| old.inode.clone())
    }
}
