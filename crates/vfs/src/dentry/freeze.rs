//! B1: a super block's freeze (FIFREEZE, snapshots, the Reload's stop): writers take a guard that waits while
//! the file system is frozen, and `freeze` drains the guards under way before the file system's own part.

use super::{SuperBlock, interrupted};
use crate::Errno;
use core::sync::atomic::Ordering;
use uapi::errno::*;

impl SuperBlock {
    pub fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::SeqCst)
    }
    /// B1: every change of file content takes this guard for the duration of the change. While the file
    /// system is frozen it waits (in 100 ms slices, a `vfs freeze.writer_waits` event after 10 s) and answers
    /// EINTR when the calling program was killed meanwhile (Linux waits uninterruptibly here; B4 wants an end).
    pub fn write_begin(&self) -> Result<WriteGuard<'_>, Errno> {
        let mut slices = 0u64;
        loop {
            self.wait_thawed_counting(&mut slices)?;
            // Dekker pair with `freeze`: announce the writer, then look at the flag (both SeqCst).
            self.writers.fetch_add(1, Ordering::SeqCst);
            if !self.frozen.load(Ordering::SeqCst) {
                return Ok(WriteGuard(self));
            }
            // A freeze started meanwhile: step back so it can drain, then wait for the thaw.
            self.write_end();
        }
    }
    /// Waits until the file system is not frozen, without taking a guard (callers that are about to take
    /// another lock first wait here, so they do not wait while holding it).
    pub fn wait_thawed(&self) -> Result<(), Errno> {
        self.wait_thawed_counting(&mut 0)
    }
    fn wait_thawed_counting(&self, slices: &mut u64) -> Result<(), Errno> {
        while self.is_frozen() {
            if interrupted() {
                klog::event!(Info, "vfs", "freeze.writer_interrupted", fs = self.fstype, dev = self.dev, waited_ms = *slices * 100);
                return Err(EINTR);
            }
            // The kill check stays outside the condition: conditions run while the thread is about to block
            // and must be cheap; a kill is seen within one slice.
            if !self.freeze_wq.wait_until_timeout(|| !self.is_frozen(), FREEZE_SLICE_NS) {
                *slices += 1;
                if *slices == 100 {
                    klog::event!(Warn, "vfs", "freeze.writer_waits", fs = self.fstype, dev = self.dev, seconds = 10);
                }
            }
        }
        Ok(())
    }
    fn write_end(&self) {
        if self.writers.fetch_sub(1, Ordering::SeqCst) == 1 && self.frozen.load(Ordering::SeqCst) {
            self.freeze_wq.wake_all();
        }
    }
    /// Waits at most `ns` for a freeze someone else holds to end (the kernel's own freezer, which must not wait
    /// for a holder that never thaws); whether the file system is thawed.
    pub(crate) fn wait_thawed_for(&self, ns: u64) -> bool {
        self.freeze_wq.wait_until_timeout(|| !self.is_frozen(), ns)
    }
    /// Content changes under way (B1 freeze waits for 0).
    pub fn writers(&self) -> usize {
        self.writers.load(Ordering::SeqCst)
    }
}

/// One content change in progress (see `SuperBlock::write_begin`).
pub struct WriteGuard<'a>(&'a SuperBlock);

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        self.0.write_end();
    }
}

/// How often a writer held back by a freeze looks for a kill.
const FREEZE_SLICE_NS: u64 = 100_000_000;
/// How long `freeze` waits for changes already under way (tmpfs changes are memory copies: generous).
pub(crate) const FREEZE_DRAIN_NS: u64 = 10_000_000_000;

impl crate::FsFreeze for SuperBlock {
    /// Freezing holds new changes back and waits until the ones under way are done (quiescent); then the
    /// file system writes back and commits (`FsOps::freeze_fs`; tmpfs has nothing to write). If the changes do
    /// not end within 10 s the freeze is given up with EBUSY.
    fn freeze(&self) -> Result<(), Errno> {
        if self.frozen.swap(true, Ordering::SeqCst) {
            return Err(EBUSY);
        }
        if !self.freeze_wq.wait_until_timeout(|| self.writers.load(Ordering::SeqCst) == 0, FREEZE_DRAIN_NS) {
            let busy = self.writers();
            self.frozen.store(false, Ordering::SeqCst);
            self.freeze_wq.wake_all();
            klog::event!(Warn, "vfs", "freeze.busy", fs = self.fstype, dev = self.dev, writers = busy; "changes under way did not end; not frozen");
            return Err(EBUSY);
        }
        if let Some(ops) = &self.ops
            && let Err(e) = ops.freeze_fs()
        {
            self.frozen.store(false, Ordering::SeqCst);
            self.freeze_wq.wake_all();
            klog::event!(Warn, "vfs", "freeze.fs_failed", fs = self.fstype, dev = self.dev, errno = e; "the file system could not freeze; not frozen");
            return Err(e);
        }
        klog::event!(Info, "vfs", "freeze", fs = self.fstype, dev = self.dev);
        Ok(())
    }
    fn thaw(&self) {
        if self.is_frozen()
            && let Some(ops) = &self.ops
        {
            ops.thaw_fs();
        }
        if self.frozen.swap(false, Ordering::SeqCst) {
            klog::event!(Info, "vfs", "thaw", fs = self.fstype, dev = self.dev);
        }
        self.freeze_wq.wake_all();
    }
}
