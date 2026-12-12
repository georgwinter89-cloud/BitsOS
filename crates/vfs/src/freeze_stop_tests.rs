//! W69 DF host tests: `writeback::freeze_for_stop`, the Reload's freeze after its write-back. Each file system with
//! a freeze of its own is frozen once however often it is mounted, one another holder thaws soon is waited for and
//! frozen, one a holder keeps is left to it, a failing freeze is counted, and `Held::thaw` lets held writers go on.
//! No other test of this binary mounts a file system with a freeze of its own, so the counts are this test's.

extern crate std;

use crate::dentry::{Dentry, SuperBlock};
use crate::inode::{Cred, Data, Inode};
use crate::mount_ns::MountNs;
use crate::ops::Ctx;
use crate::{Errno, FsFreeze, writeback};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use uapi::errno::*;

#[derive(Default)]
struct Fake {
    fails: bool,
    freezes: AtomicUsize,
    thaws: AtomicUsize,
}

impl crate::fsops::FsOps for Fake {
    fn load_dir(&self, _: &Arc<Dentry>) -> Result<(), Errno> {
        Ok(())
    }
    fn create(&self, _: &Arc<Dentry>, _: &[u8], _: u32, _: Cred) -> Result<Arc<Inode>, Errno> {
        Err(EROFS)
    }
    fn remove(&self, _: &Arc<Dentry>, _: &Arc<Dentry>) -> Result<(), Errno> {
        Err(EROFS)
    }
    fn rename(&self, _: &Arc<Dentry>, _: &Arc<Dentry>, _: &Arc<Dentry>, _: &[u8], _: Option<&Arc<Dentry>>) -> Result<(), Errno> {
        Err(EROFS)
    }
    fn statfs(&self) -> Result<crate::statfs::StatFs, Errno> {
        Err(ENOSYS)
    }
    fn freeze_fs(&self) -> Result<(), Errno> {
        self.freezes.fetch_add(1, Ordering::SeqCst);
        if self.fails { Err(EIO) } else { Ok(()) }
    }
    fn thaw_fs(&self) {
        self.thaws.fetch_add(1, Ordering::SeqCst);
    }
    fn can_freeze(&self) -> bool {
        true
    }
}

/// A fake file system mounted on each of `at` in `ns`.
fn mounted(ns: &MountNs, fails: bool, at: &[&[u8]]) -> (Arc<Fake>, Arc<SuperBlock>) {
    let ops = Arc::new(Fake { fails, ..Fake::default() });
    let sb = SuperBlock::with_ops("w69-freeze-fake", ops.clone());
    let root = Dentry::new_root(sb.clone(), Inode::new(sb.next_ino(), uapi::S_IFDIR | 0o755, Cred::ROOT, Data::Dir));
    let c = Ctx::kernel(ns);
    for p in at {
        c.mkdir(None, p, 0o755).unwrap();
        let here = c.lookup(None, p, true).unwrap();
        ns.mount(&here, sb.clone(), root.clone(), false).unwrap();
    }
    (ops, sb)
}

/// Fails without the dedup across mounts (the bind's second freeze is EBUSY: failed 2), without the wait for a
/// holder that thaws soon (it is counted as already, not frozen), when a holder that keeps its freeze is waited for
/// without bound (the call never returns) or thawed, when a failing freeze is not counted, or when `Held::thaw`
/// does not let a writer held by the freeze go on.
#[test]
fn freeze_for_stop_freezes_each_once_waits_for_a_holder_and_thaws() {
    let ns = MountNs::new_empty();
    let (a_ops, a) = mounted(&ns, false, &[b"/a", b"/a2"]);
    let (_, failing) = mounted(&ns, true, &[b"/f"]);
    let (soon_ops, soon) = mounted(&ns, false, &[b"/s"]);
    let (keep_ops, keep) = mounted(&ns, false, &[b"/k"]);
    soon.freeze().unwrap();
    keep.freeze().unwrap();
    let holder = {
        let soon = soon.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            soon.thaw();
        })
    };

    let held = writeback::freeze_for_stop();
    holder.join().unwrap();
    assert_eq!((held.frozen(), held.already, held.failed), (2, 1, 1), "frozen, already, failed");
    assert_eq!(a_ops.freezes.load(Ordering::SeqCst), 1, "mounted twice, frozen once");
    assert!(a.is_frozen() && soon.is_frozen() && keep.is_frozen());
    assert!(!failing.is_frozen(), "a failed freeze leaves the file system thawed");
    assert_eq!(soon_ops.freezes.load(Ordering::SeqCst), 2, "the holder's freeze, then the stop's own");
    assert!(failing.write_begin().is_ok(), "a file system that could not be frozen takes changes");

    let done = Arc::new(AtomicBool::new(false));
    let writer = {
        let (a, done) = (a.clone(), done.clone());
        std::thread::spawn(move || {
            let r = a.write_begin().map(drop);
            done.store(true, Ordering::SeqCst);
            r
        })
    };
    std::thread::sleep(Duration::from_millis(300));
    assert!(!done.load(Ordering::SeqCst), "a writer waits while the stop holds the freeze");
    held.thaw();
    assert_eq!(writer.join().unwrap(), Ok(()), "the writer goes on after the thaw");
    assert!(!a.is_frozen() && !soon.is_frozen());
    assert_eq!(a_ops.thaws.load(Ordering::SeqCst), 1);
    assert!(keep.is_frozen(), "the holder's freeze is the holder's to end");
    assert_eq!(keep_ops.thaws.load(Ordering::SeqCst), 0);
    keep.thaw();
}
