//! The VFS side of an ext4 volume: `vfs::FsOps` (names on the disk first, the dentry tree follows), one VFS
//! inode per disk inode (hard links share it; the inode number is the disk's, stable across mounts), and
//! mounting a volume into a view.

use crate::dir::FT_DIR;
use crate::file::{Ext4File, Ops};
use crate::inode::{self as di, DiskInode, Stamp};
use crate::vol::{Meta, Volume};
use crate::vol_ns::{rdev_of, Kind};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use crate::errno::*;
use ksync::SpinLock;
use vfs::inode::{Cred, Data, Inode};
use vfs::mount_ns::{Mount, MountNs};
use vfs::setattr::{SetAttr, ATTR_ATIME, ATTR_CTIME, ATTR_GID, ATTR_MODE, ATTR_MTIME, ATTR_UID};
use vfs::{Dentry, SuperBlock};

pub struct Ext4Ops {
    /// BIGDIR: the volume's place on the list of those asked for memory (its directory indexes). Declared above
    /// `vol` so it is dropped first: the reclaim thread then never holds the volume's last reference
    /// (`vfs::meta_shrink`), and the unmount's last commit runs here, not there.
    _shrink: vfs::meta_shrink::Registration,
    pub vol: Arc<Volume>,
    inodes: SpinLock<Inodes>,
    /// BIGDIR: st_size and st_blocks of directories for fstat without the volume lock (the volume keeps them).
    dir_stats: Arc<crate::dirstat::DirStats>,
}

#[derive(Default)]
struct Inodes {
    map: BTreeMap<u32, Weak<Inode>>,
    /// Size of the map after the last sweep of dead entries.
    swept: usize,
}

/// auto_da_alloc (linux-7.3.1/fs/ext4/namei.c:3877, VS-2 CR4): a file renamed over another gets its data written
/// first, so a cut after the rename's commit never finds the new name with 0 bytes (the write-then-rename save
/// Brave's profile uses). Linux ignores the result too; the rename goes on (the failure is logged).
fn flush_replacing(old: &Arc<Inode>) -> Result<(), i64> {
    replace_written(old, old.sync(vfs::pagecache::SyncKind::Background))
}

/// `flush_replacing` under the names lock, after `before_replace` wrote the file: only what came since. Dirty
/// pages are written; a write-back step of the file that took its pages in between (the flusher's, their dirty
/// marks gone) is waited for at the cache's write-back lock, so the rename joins the journal after that step's
/// `write_end` booked the size and extents, as the whole sync before W67 did. Neither walks a clean file's pages.
fn flush_replacing_since(old: &Arc<Inode>) -> Result<(), i64> {
    let Some(c) = old.page_cache() else { return Ok(()) };
    let one = c.lock_sync();
    if c.own_dirty() == 0 {
        return Ok(());
    }
    replace_written(old, c.sync_ranges_locked(&one, &[(0, u64::MAX)], vfs::pagecache::SyncKind::Background))
}

fn replace_written(old: &Arc<Inode>, r: Result<(), i64>) -> Result<(), i64> {
    if let Err(e) = r {
        klog::event!(Warn, "ext4", "rename.flush_failed", ino = ino_of(old)?, errno = e; "the renamed file's data was not written before the rename");
    }
    Ok(())
}

fn ino_of(i: &Inode) -> Result<u32, i64> {
    u32::try_from(i.meta.ino).map_err(|_| EXDEV)
}

impl Ext4Ops {
    pub fn new(vol: Arc<Volume>) -> Arc<Ext4Ops> {
        let dir_stats = vol.dir_stats();
        let weak: Weak<Volume> = Arc::downgrade(&vol);
        let _shrink = vfs::meta_shrink::register(weak);
        Arc::new(Ext4Ops { _shrink, vol, inodes: SpinLock::named("ext4.inodes", Inodes::default()), dir_stats })
    }

    fn known(&self, ino: u32) -> Option<Arc<Inode>> {
        self.inodes.lock().map.get(&ino).and_then(Weak::upgrade)
    }

    fn remember(&self, ino: u32, i: &Arc<Inode>) {
        let mut t = self.inodes.lock();
        t.map.insert(ino, Arc::downgrade(i));
        if t.map.len() > 2 * t.swept.max(64) {
            t.map.retain(|_, w| w.strong_count() > 0);
            t.swept = t.map.len();
        }
    }

    fn forget_name(&self, ino: u32) {
        self.inodes.lock().map.remove(&ino);
    }

    /// The VFS inode of disk inode `ino` (the one already in use, or a new one from `d`).
    pub fn inode_of(&self, ino: u32, d: Option<DiskInode>, data: Option<&Data>) -> Result<Arc<Inode>, i64> {
        if let Some(i) = self.known(ino) {
            return Ok(i);
        }
        let d = match d {
            Some(d) => d,
            None => self.vol.stat(ino)?,
        };
        let mode = d.mode() as u32;
        let mut file = None;
        let mut fifo = None;
        let data = match (d.ftype(), data) {
            (di::S_IFREG, _) => {
                let hold = self.vol.hold(ino)?;
                let f = Ext4File::new(self.vol.clone(), ino, d.size(), hold);
                file = Some(f.clone());
                Data::External(Box::new(Ops(f)))
            }
            (di::S_IFDIR, _) => Data::Dir,
            (di::S_IFLNK, _) => Data::Symlink(self.vol.readlink(ino)?),
            (_, Some(Data::Device(f))) => Data::Device(f.clone()),
            (di::S_IFIFO, _) => {
                let f = Arc::new(vfs::pipe::Fifo::new());
                fifo = Some(f.clone());
                Data::Device(f)
            }
            (t @ (di::S_IFCHR | di::S_IFBLK), _) => Data::Device(Arc::new(vfs::special::Special::new(t as u32, rdev_of(&d)))),
            (t, _) => Data::Device(Arc::new(vfs::special::Special::new(t as u32, 0))),
        };
        let i = Inode::new(ino as u64, mode, Cred { uid: d.uid(), gid: d.gid() }, data);
        i.meta.set_times(d.time(Stamp::A), d.time(Stamp::M), d.time(Stamp::C), d.time(Stamp::Cr));
        i.meta.set_nlink(d.links() as u32);
        if let Some(f) = file {
            f.set_inode(&i);
        }
        if let Some(f) = fifo {
            f.attach(&i);
        }
        self.remember(ino, &i);
        Ok(i)
    }
}

impl vfs::FsOps for Ext4Ops {
    /// ext4 names are their bytes (no casefold directories in V2): a lookup that misses the loaded directory
    /// ends in the VFS, the volume is not asked.
    fn exact_names(&self) -> bool {
        true
    }

    fn load_dir(&self, dir: &Arc<Dentry>) -> Result<(), i64> {
        for (name, ino, _) in self.vol.list(ino_of(&dir.inode)?)? {
            let inode = self.inode_of(ino, None, None)?;
            match dir.attach_loaded(&name, inode) {
                Ok(_) | Err(EEXIST) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn create(&self, dir: &Arc<Dentry>, name: &[u8], mode: u32, cred: Cred) -> Result<Arc<Inode>, i64> {
        self.create_node(dir, name, mode, cred, &Data::Dir)
    }

    fn create_node(&self, dir: &Arc<Dentry>, name: &[u8], mode: u32, cred: Cred, data: &Data) -> Result<Arc<Inode>, i64> {
        let kind = match (mode & uapi::S_IFMT, data) {
            (uapi::S_IFREG, _) => Kind::Reg,
            (uapi::S_IFDIR, _) => Kind::Dir,
            (uapi::S_IFLNK, Data::Symlink(t)) => Kind::Symlink(t),
            (uapi::S_IFIFO, _) => Kind::Fifo,
            (t, Data::Device(f)) if t == uapi::S_IFCHR || t == vfs::abi::S_IFBLK => Kind::Dev(f.rdev()),
            (vfs::abi::S_IFSOCK, _) => Kind::Sock,
            _ => return Err(EPERM),
        };
        let d = self.vol.create(ino_of(&dir.inode)?, name, mode as u16, cred.uid, cred.gid, kind)?;
        self.inode_of(d.ino, Some(d), Some(data))
    }

    fn link(&self, dir: &Arc<Dentry>, name: &[u8], inode: &Arc<Inode>) -> Result<(), i64> {
        let ino = ino_of(inode)?;
        // Only an inode of this volume (an O_TMPFILE inode of tmpfs or another mount: EXDEV).
        if !self.known(ino).is_some_and(|k| Arc::ptr_eq(&k, inode)) {
            return Err(EXDEV);
        }
        self.vol.link(ino_of(&dir.inode)?, name, ino)
    }

    fn remove(&self, dir: &Arc<Dentry>, victim: &Arc<Dentry>) -> Result<(), i64> {
        let ino = ino_of(&victim.inode)?;
        self.vol.remove(ino_of(&dir.inode)?, &victim.name(), ino)?;
        if !victim.inode.is_reg() && (victim.is_dir() || victim.inode.meta.nlink() <= 1) {
            self.forget_name(ino);
        }
        Ok(())
    }

    /// W67: the data of a file renamed over another is written here, before the names lock (`flush_replacing`).
    fn before_replace(&self, old: &Arc<Inode>) -> Result<(), i64> {
        flush_replacing(old)
    }

    fn rename(&self, odir: &Arc<Dentry>, old: &Arc<Dentry>, ndir: &Arc<Dentry>, nname: &[u8], target: Option<&Arc<Dentry>>) -> Result<(), i64> {
        let t = match target {
            Some(t) => Some(ino_of(&t.inode)?),
            None => None,
        };
        // `before_replace` wrote it already (or the target appeared after that look): only what came since.
        if t.is_some() && old.inode.is_reg() {
            flush_replacing_since(&old.inode)?;
        }
        self.vol.rename(ino_of(&odir.inode)?, &old.name(), ino_of(&old.inode)?, ino_of(&ndir.inode)?, nname, t)?;
        if let (Some(t), Some(td)) = (t, target)
            && !td.inode.is_reg()
            && (td.is_dir() || td.inode.meta.nlink() <= 1)
        {
            self.forget_name(t);
        }
        Ok(())
    }

    fn exchange(&self, a: &Arc<Dentry>, b: &Arc<Dentry>) -> Result<(), i64> {
        let (pa, pb) = (a.parent().ok_or(ENOENT)?, b.parent().ok_or(ENOENT)?);
        self.vol.exchange(ino_of(&pa.inode)?, &a.name(), ino_of(&a.inode)?, ino_of(&pb.inode)?, &b.name(), ino_of(&b.inode)?)
    }

    /// fsync of a directory, syncfs: every change committed and on stable storage (Linux `ext4_sync_fs` and a
    /// directory's `ext4_sync_file`: a journal commit, `flush`). W67: not `sync_fs`, which also empties the log
    /// under `ext4.vol` (the home writes of the whole log at the device: 10 s in the jam); that is for unmount,
    /// freeze and the stop pass. Except while a transaction written around the log has its mark on the superblock
    /// (`write_around`, rare): only `make_clean` clears it, so this sync does, and a cut after it never leaves a
    /// volume that mounts read-only for e2fsck.
    fn sync(&self) -> Result<(), i64> {
        let marked = crate::le::g16(&self.vol.lock().sb, crate::sb::STATE) & crate::sb::STATE_ERROR != 0;
        if marked { self.vol.sync_fs() } else { self.vol.flush() }
    }

    /// `freeze_super`'s `sync_filesystem` + `ext4_freeze`: every file's dirty pages written back (their
    /// mappings join the running transaction), then the volume commits, empties its log and marks itself
    /// clean; changes wait until `thaw_fs`.
    fn freeze_fs(&self) -> Result<(), i64> {
        let live: Vec<Arc<Inode>> = self.inodes.lock().map.values().filter_map(Weak::upgrade).collect();
        for i in live.iter().filter(|i| i.is_reg()) {
            i.sync(vfs::pagecache::SyncKind::Background)?;
        }
        self.vol.freeze()
    }

    fn thaw_fs(&self) {
        self.vol.thaw();
    }

    fn can_freeze(&self) -> bool {
        true
    }

    /// `ext4_setattr` without the size part (truncate has its own path): mode, owner and times stored as
    /// given (the VFS checked permissions and fills ctime).
    fn setattr(&self, d: &Dentry, a: &mut SetAttr) -> Result<(), i64> {
        let mut m = Meta::default();
        if a.valid & ATTR_MODE != 0 {
            m.mode = Some((a.mode & 0o7777) as u16);
        }
        if a.valid & ATTR_UID != 0 {
            m.uid = Some(a.uid);
        }
        if a.valid & ATTR_GID != 0 {
            m.gid = Some(a.gid);
        }
        if a.valid & ATTR_ATIME != 0 {
            m.atime = Some(a.atime);
        }
        if a.valid & ATTR_MTIME != 0 {
            m.mtime = Some(a.mtime);
        }
        if a.valid & ATTR_CTIME != 0 {
            m.ctime = Some(a.ctime);
        }
        self.vol.store_meta(ino_of(&d.inode)?, m)
    }

    fn statfs(&self) -> Result<vfs::statfs::StatFs, i64> {
        self.vol.statfs()
    }

    /// st_size and st_blocks of a directory as Linux ext4 shows them (its blocks, `ext4_getattr`). BIGDIR: from
    /// the numbers the volume keeps in step with the directory's inode, without `ext4.vol` (Steam: 1250 fstat of
    /// a directory per second behind the changes); the volume is asked once per directory.
    fn dir_attr(&self, dir: &Inode) -> Option<(u64, u64)> {
        let ino = ino_of(dir).ok()?;
        self.dir_stats.get(ino).or_else(|| self.vol.dir_stat_slow(ino).ok())
    }

    /// `ext4_fileattr_get` (linux-7.3.1/fs/ext4/ioctl.c:995): the disk inode's visible flags, PROJINHERIT not on
    /// regular files. Wine asks it of every directory it looks into (casefold).
    fn fileattr_flags(&self, inode: &Inode) -> Option<Result<u32, i64>> {
        Some(ino_of(inode).and_then(|ino| self.vol.stat(ino)).map(|d| {
            let f = d.flags() & di::FL_USER_VISIBLE;
            if d.ftype() == di::S_IFREG { f & !di::FL_PROJINHERIT } else { f }
        }))
    }
}

/// A super block and root dentry for `vol` (fstype "ext4").
pub fn super_block(vol: &Arc<Volume>) -> Result<(Arc<SuperBlock>, Arc<Dentry>), i64> {
    let ops = Ext4Ops::new(vol.clone());
    let root = ops.inode_of(di::ROOT, None, None)?;
    if !root.is_dir() {
        return Err(EUCLEAN);
    }
    let sb = SuperBlock::with_ops("ext4", ops);
    // BIGDIR: the directory indexes are charged to the mount's pool (and given back when memory is short:
    // `Ext4Ops::new` listed the volume).
    vol.set_meta_pool(sb.pool.clone());
    // A read-only mount replays a dirty journal in memory (FS-8b): no `norecovery` any more.
    sb.set_options(",errors=remount-ro");
    let d = Dentry::new_root(sb.clone(), root);
    Ok((sb, d))
}

/// Mounts `vol` at `path` of `ns` (the directory is made when missing); read-only when the volume is.
pub fn mount(vol: &Arc<Volume>, ns: &MountNs, path: &str) -> Result<Arc<Mount>, i64> {
    ns.mkdir_p(path)?;
    let at = ns.lookup_path(path.as_bytes(), true)?;
    let (sb, root) = super_block(vol)?;
    ns.mount(&at, sb, root, !vol.writable())
}

/// Every name below a directory of a mounted volume (tests): (path, is_dir).
pub fn names(vol: &Volume, dir: u32) -> Result<Vec<(Vec<u8>, bool)>, i64> {
    Ok(vol.list(dir)?.into_iter().map(|(n, _, ft)| (n, ft == FT_DIR)).collect())
}
